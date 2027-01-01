//! 无环境权限的 Wasm 工具运行时。
//!
//! 模块只能拿到显式的输入字节，通过导出的 `memory` 与 `run(ptr, len) -> i64` 返回结果；
//! 不链接 WASI、文件系统、网络或进程宿主函数。计算受 fuel、墙钟超时、内存上限和输出上限
//! 约束，任何超限都以稳定错误码失败，不向调用方泄露模块内部细节。
//!
//! `WasmModule` 由可选 feature `wasm-runtime` 控制；关闭时不链接 wasmtime，
//! 仍保留错误类型与输出归一化等无运行时依赖的辅助函数。

#[cfg(feature = "wasm-runtime")]
use std::time::{Duration, Instant};

use thiserror::Error;
#[cfg(feature = "wasm-runtime")]
use wasmtime::{Config, Engine, Instance, Memory, Module, Store, StoreLimits, StoreLimitsBuilder};

/// 运行时限制。默认值面向单次工具调用，宿主可按工具覆盖。
#[derive(Debug, Clone, Copy)]
pub struct WasmLimits {
    pub fuel: u64,
    pub max_memory_bytes: usize,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub max_instances: usize,
}

impl Default for WasmLimits {
    fn default() -> Self {
        Self {
            fuel: 10_000_000,
            max_memory_bytes: 16 * 1024 * 1024,
            max_input_bytes: 1024 * 1024,
            max_output_bytes: 4 * 1024 * 1024,
            max_instances: 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum WasmError {
    #[error("the wasm module could not be compiled")]
    InvalidModule,
    #[error("the wasm module could not be instantiated")]
    InstantiationFailed,
    #[error("the wasm module does not export the required ABI")]
    MissingExport,
    #[error("the wasm input exceeds the configured limit")]
    InputTooLarge,
    #[error("the wasm output exceeds the configured limit")]
    OutputTooLarge,
    #[error("the wasm output is not valid UTF-8")]
    InvalidOutput,
    #[error("the wasm output address is outside memory")]
    OutputOutOfBounds,
    #[error("the wasm execution ran out of fuel")]
    FuelExhausted,
    #[error("the wasm execution timed out")]
    Timeout,
    #[error("the wasm execution trapped")]
    Trapped,
    #[error("the wasm runtime is unavailable")]
    Unavailable,
}

/// 已编译的模块与共享引擎；每次调用使用独立 Store，互不共享内存或燃料。
#[cfg(feature = "wasm-runtime")]
pub struct WasmModule {
    engine: Engine,
    module: Module,
    limits: WasmLimits,
}

#[cfg(feature = "wasm-runtime")]
impl WasmModule {
    pub fn compile(bytes: &[u8], limits: WasmLimits) -> Result<Self, WasmError> {
        let mut config = Config::new();
        config.consume_fuel(true);
        config.epoch_interruption(true);
        let engine = Engine::new(&config).map_err(|_| WasmError::Unavailable)?;
        let module = Module::new(&engine, bytes).map_err(|_| WasmError::InvalidModule)?;
        Ok(Self {
            engine,
            module,
            limits,
        })
    }

    /// 执行一次调用。超时通过 epoch 中断实现；返回的字节已按输出上限校验。
    pub async fn execute(&self, input: &[u8], timeout: Duration) -> Result<Vec<u8>, WasmError> {
        if input.len() > self.limits.max_input_bytes {
            return Err(WasmError::InputTooLarge);
        }
        let engine = self.engine.clone();
        let module = self.module.clone();
        let limits = self.limits;
        let input = input.to_vec();
        let interrupt_engine = engine.clone();
        let interrupt = tokio::spawn(async move {
            tokio::time::sleep(timeout).await;
            interrupt_engine.increment_epoch();
        });
        let started = Instant::now();
        let joined = tokio::task::spawn_blocking(move || run(&engine, &module, limits, &input))
            .await
            .map_err(|_| WasmError::Unavailable);
        interrupt.abort();
        match joined {
            Ok(Ok(output)) => Ok(output),
            Ok(Err(error)) => {
                if started.elapsed() >= timeout {
                    Err(WasmError::Timeout)
                } else {
                    Err(error)
                }
            }
            Err(error) => Err(error),
        }
    }
}

#[cfg(feature = "wasm-runtime")]
struct RuntimeState {
    limits: StoreLimits,
}

#[cfg(feature = "wasm-runtime")]
fn run(
    engine: &Engine,
    module: &Module,
    limits: WasmLimits,
    input: &[u8],
) -> Result<Vec<u8>, WasmError> {
    let state = RuntimeState {
        limits: StoreLimitsBuilder::new()
            .memory_size(limits.max_memory_bytes)
            .instances(limits.max_instances)
            .build(),
    };
    let mut store = Store::new(engine, state);
    store.limiter(|state| &mut state.limits);
    store
        .set_fuel(limits.fuel)
        .map_err(|_| WasmError::Unavailable)?;
    store.set_epoch_deadline(1);
    let instance =
        Instance::new(&mut store, module, &[]).map_err(|_| WasmError::InstantiationFailed)?;
    let memory = instance
        .get_memory(&mut store, "memory")
        .ok_or(WasmError::MissingExport)?;
    let run = instance
        .get_typed_func::<(i32, i32), i64>(&mut store, "run")
        .map_err(|_| WasmError::MissingExport)?;

    write_input(&mut store, &memory, input)?;
    let input_len = i32::try_from(input.len()).map_err(|_| WasmError::InputTooLarge)?;
    let packed = run
        .call(&mut store, (0, input_len))
        .map_err(|error| trap_error(&error))?;
    read_output(&store, &memory, packed, limits.max_output_bytes)
}

#[cfg(feature = "wasm-runtime")]
fn write_input(
    store: &mut Store<RuntimeState>,
    memory: &Memory,
    input: &[u8],
) -> Result<(), WasmError> {
    if input.is_empty() {
        return Ok(());
    }
    let end = input.len();
    let data = memory.data_mut(store);
    if data.len() < end {
        return Err(WasmError::InputTooLarge);
    }
    data[..end].copy_from_slice(input);
    Ok(())
}

#[cfg(feature = "wasm-runtime")]
fn read_output(
    store: &Store<RuntimeState>,
    memory: &Memory,
    packed: i64,
    max_output: usize,
) -> Result<Vec<u8>, WasmError> {
    if packed < 0 {
        return Err(WasmError::OutputOutOfBounds);
    }
    let packed = packed as u64;
    let pointer = (packed >> 32) as usize;
    let length = (packed & 0xffff_ffff) as usize;
    if length > max_output {
        return Err(WasmError::OutputTooLarge);
    }
    let data = memory.data(store);
    let end = pointer
        .checked_add(length)
        .ok_or(WasmError::OutputOutOfBounds)?;
    if end > data.len() {
        return Err(WasmError::OutputOutOfBounds);
    }
    Ok(data[pointer..end].to_vec())
}

#[cfg(feature = "wasm-runtime")]
fn trap_error(error: &wasmtime::Error) -> WasmError {
    // 同时检查 Display 与 Debug：不同 wasmtime 版本把中断/燃料原因放在不同的链节点。
    let display = error.to_string();
    let debug = format!("{error:?}");
    if display.contains("epoch") || debug.contains("epoch") {
        WasmError::Timeout
    } else if display.contains("fuel") || debug.contains("fuel") || debug.contains("OutOfFuel") {
        WasmError::FuelExhausted
    } else {
        WasmError::Trapped
    }
}

#[cfg(all(test, feature = "wasm-runtime"))]
mod tests {
    use super::*;
    use wat::parse_str;

    fn module(wat: &str) -> WasmModule {
        WasmModule::compile(&parse_str(wat).unwrap(), WasmLimits::default()).unwrap()
    }

    const ECHO: &str = r#"
        (module
          (memory (export "memory") 1)
          (func (export "run") (param i32 i32) (result i64)
            local.get 0
            i64.extend_i32_u
            i64.const 32
            i64.shl
            local.get 1
            i64.extend_i32_u
            i64.or))
    "#;

    #[tokio::test]
    async fn echoes_input_bytes_through_the_exported_memory() {
        let module = module(ECHO);
        let output = module
            .execute(b"hello wasm", Duration::from_secs(5))
            .await
            .unwrap();
        assert_eq!(output, b"hello wasm");
    }

    #[tokio::test]
    async fn rejects_modules_that_need_ambient_imports() {
        let wasm = parse_str(
            r#"
            (module
              (import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))
              (memory (export "memory") 1))
            "#,
        )
        .unwrap();
        let module = WasmModule::compile(&wasm, WasmLimits::default()).unwrap();
        assert_eq!(
            module.execute(b"", Duration::from_secs(5)).await,
            Err(WasmError::InstantiationFailed)
        );
    }

    #[tokio::test]
    async fn enforces_fuel_timeout_memory_and_output_limits() {
        let spin = WasmModule::compile(
            &parse_str(
                r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "run") (param i32 i32) (result i64)
                    (loop $again br $again)
                    i64.const 0))
                "#,
            )
            .unwrap(),
            WasmLimits {
                // 燃料足够大，让墙钟超时先触发。
                fuel: 10_000_000_000,
                ..WasmLimits::default()
            },
        )
        .unwrap();
        assert_eq!(
            spin.execute(b"", Duration::from_millis(200)).await,
            Err(WasmError::Timeout)
        );

        let output_too_large = WasmModule::compile(
            &parse_str(
                r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "run") (param i32 i32) (result i64)
                    i64.const 0
                    i64.const 4096
                    i64.or))
                "#,
            )
            .unwrap(),
            WasmLimits {
                max_output_bytes: 16,
                ..WasmLimits::default()
            },
        )
        .unwrap();
        assert_eq!(
            output_too_large.execute(b"", Duration::from_secs(5)).await,
            Err(WasmError::OutputTooLarge)
        );

        let traps = module(
            r#"
            (module
              (memory (export "memory") 1)
              (func (export "run") (param i32 i32) (result i64)
                unreachable
                i64.const 0))
            "#,
        );
        assert_eq!(
            traps.execute(b"", Duration::from_secs(5)).await,
            Err(WasmError::Trapped)
        );

        let limited = WasmModule::compile(
            &parse_str(
                r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "run") (param i32 i32) (result i64)
                    i32.const 1024
                    memory.grow
                    i32.const -1
                    i32.eq
                    if
                      unreachable
                    end
                    i64.const 0))
                "#,
            )
            .unwrap(),
            WasmLimits {
                max_memory_bytes: 64 * 1024,
                ..WasmLimits::default()
            },
        )
        .unwrap();
        assert!(limited.execute(b"", Duration::from_secs(5)).await.is_err());

        let fuel_limited = WasmModule::compile(
            &parse_str(
                r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "run") (param i32 i32) (result i64)
                    (loop $again br $again)
                    i64.const 0))
                "#,
            )
            .unwrap(),
            WasmLimits {
                fuel: 10_000,
                ..WasmLimits::default()
            },
        )
        .unwrap();
        assert_eq!(
            fuel_limited.execute(b"", Duration::from_secs(5)).await,
            Err(WasmError::FuelExhausted)
        );
    }

    #[tokio::test]
    async fn rejects_oversized_input_and_bad_abi() {
        let limits = WasmLimits {
            max_input_bytes: 4,
            ..WasmLimits::default()
        };
        let small = WasmModule::compile(&parse_str(ECHO).unwrap(), limits).unwrap();
        assert_eq!(
            small.execute(b"hello", Duration::from_secs(5)).await,
            Err(WasmError::InputTooLarge)
        );

        let no_memory =
            module(r#"(module (func (export "run") (param i32 i32) (result i64) i64.const 0))"#);
        assert_eq!(
            no_memory.execute(b"", Duration::from_secs(5)).await,
            Err(WasmError::MissingExport)
        );
    }
}

/// 把模块输出归一化为模型可见文本：严格 UTF-8、去掉 C0 控制字符（保留换行/制表）、限界。
pub fn normalize_output(bytes: &[u8], max_bytes: usize) -> Result<String, WasmError> {
    if bytes.len() > max_bytes {
        return Err(WasmError::OutputTooLarge);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| WasmError::InvalidOutput)?;
    Ok(text
        .chars()
        .filter(|character| matches!(character, '\n' | '\r' | '\t') || !character.is_control())
        .collect())
}

#[cfg(test)]
mod output_tests {
    use super::*;

    #[test]
    fn normalizes_utf8_and_strips_control_characters() {
        assert_eq!(
            normalize_output(b"hello\nworld", 64).unwrap(),
            "hello\nworld"
        );
        assert_eq!(normalize_output(b"a\x00b\x01c\td", 64).unwrap(), "abc\td");
        assert_eq!(normalize_output(b"\xff", 64), Err(WasmError::InvalidOutput));
        assert_eq!(
            normalize_output(b"12345", 4),
            Err(WasmError::OutputTooLarge)
        );
    }
}
