/* Workbench tab vocabulary and resource addresses for the Soma desktop Workspace. */

const NATIVE_OPEN_EXTENSIONS = new Set([
  'pdf', 'png', 'jpg', 'jpeg', 'gif', 'webp', 'bmp', 'ico', 'tif', 'tiff', 'heic', 'heif',
  'avif', 'raw', 'psd',
  'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'odt', 'ods', 'odp', 'rtf', 'pages', 'numbers', 'key',
  'mp3', 'wav', 'm4a', 'aac', 'flac', 'ogg', 'opus', 'wma',
  'mp4', 'mov', 'm4v', 'avi', 'mkv', 'webm', 'wmv', 'mpg', 'mpeg',
  'zip', 'rar', '7z', 'tar', 'gz', 'bz2', 'xz', 'tgz', 'zipx', 'dmg', 'iso',
  'exe', 'dll', 'so', 'dylib', 'bin', 'o', 'a', 'class', 'jar', 'wasm',
]);

/** 文本/代码默认应用内 Preview；图片、文档、音视频和压缩包交给系统默认应用。 */
export function fileOpenMode(path) {
  const name = String(path || '').split('/').pop() || '';
  const dot = name.lastIndexOf('.');
  if (dot <= 0) return 'preview';
  const extension = name.slice(dot + 1).toLowerCase();
  return NATIVE_OPEN_EXTENSIONS.has(extension) ? 'native' : 'preview';
}

/** 将提交历史按带工具的 assistant 消息分组为 Activity 时间线；保持原有顺序。 */
export function collectActivityTurns(messages) {
  if (!Array.isArray(messages)) return [];
  const turns = [];
  for (const message of messages) {
    if (!message || !Array.isArray(message.tool_calls)) continue;
    const tools = message.tool_calls.filter((tool) => tool && typeof tool === 'object');
    if (!tools.length) continue;
    turns.push({
      index: turns.length + 1,
      createdAt: typeof message.created_at === 'string' ? message.created_at : '',
      tools,
    });
  }
  return turns;
}

/** 读取可选的工具耗时（毫秒）；无效或负数返回 null。 */
export function toolDurationMs(tool) {
  if (!tool || typeof tool !== 'object') return null;
  for (const value of [tool.duration_ms, tool.elapsed_ms]) {
    if (typeof value === 'number' && Number.isFinite(value) && value >= 0) return value;
  }
  return null;
}

const PROCESS_ONLY_TOOLS = new Set([
  'memory_search',
  'load_skill',
  'workspace_list',
  'workspace_read',
  'workspace_glob',
  'workspace_grep',
]);

function toolArtifactPath(tool, name, body) {
  if (body) {
    try {
      const data = JSON.parse(body);
      if (data && typeof data.path === 'string' && data.path) return data.path;
    } catch (_) {
      // 历史结果可能按字节截断，继续尝试读取开头仍然完整的 path 字段。
      const match = /"path"\s*:\s*"((?:\\.|[^"\\])*)"/.exec(body);
      if (match) {
        try {
          const path = JSON.parse(`"${match[1]}"`);
          if (typeof path === 'string' && path) return path;
        } catch (_) {
          // 忽略无法解码的截断路径。
        }
      }
    }
  }
  if (name === 'write_file') {
    const match = /^File written:\s*(.+)$/.exec(String(tool.summary || ''));
    if (match) return match[1].trim();
  }
  return '';
}

/** 从提交的工具调用中收集可保留的产出物：排除过程型查询和失败调用，按文件/脚本路径保留最新一份。 */
export function collectArtifacts(tools) {
  if (!Array.isArray(tools)) return [];
  const byKey = new Map();
  let index = 0;
  for (const tool of tools) {
    index += 1;
    if (!tool || typeof tool !== 'object' || tool.outcome === 'error') continue;
    const name = String(tool.name || '');
    if (PROCESS_ONLY_TOOLS.has(name)) continue;
    const body = typeof tool.body === 'string' ? tool.body : '';
    const path = toolArtifactPath(tool, name, body);
    const kind = name === 'write_file' ? 'file' : name === 'run_script' ? 'script' : 'output';
    const callId = typeof tool.call_id === 'string' ? tool.call_id : '';
    const key = kind === 'output'
      ? `output:${callId || index}`
      : `${kind}:${path || callId || index}`;
    if (byKey.has(key)) byKey.delete(key);
    byKey.set(key, { kind, path, key, tool });
  }
  return Array.from(byKey.values());
}

export const WORKBENCH_TABS = [
  { id: 'guide', kind: 'guide', titleKey: 'ui.workbench.guide', icon: 'guideSmall' },
  { id: 'files', kind: 'files', titleKey: 'ui.workbench.files', icon: 'folderClosed' },
  { id: 'results', kind: 'results', titleKey: 'ui.results.title', icon: 'check' },
  { id: 'activity', kind: 'activity', titleKey: 'ui.workbench.activity', icon: 'clock' },
  { id: 'context', kind: 'context', titleKey: 'ui.context.title', icon: 'file' },
  { id: 'terminal', kind: 'terminal', titleKey: 'ui.terminal.title', icon: 'terminal' },
  { id: 'preview', kind: 'preview', titleKey: 'ui.workbench.preview', icon: 'fileFilled' },
];

export const TAB_TITLES = Object.fromEntries(
  WORKBENCH_TABS.map((entry) => [entry.kind, entry.titleKey]),
);

export const TAB_ICONS = Object.fromEntries(
  WORKBENCH_TABS.map((entry) => [entry.kind, entry.icon]),
);

const FILE_ADDRESS = 'soma-resource://file/';
const PAGE_KINDS = new Set(['guide', 'files', 'results', 'activity', 'context']);
const PAGE_ALIASES = Object.freeze({ 'compaction-summary': 'context' });

export function fileResourceAddress(path) {
  return `${FILE_ADDRESS}${String(path)
    .split('/')
    .map((segment) => encodeURIComponent(segment))
    .join('/')}`;
}

export function tabResourceAddress(tab) {
  return `soma-resource://${tab}`;
}

/**
 * Resolve a Workbench resource address: file addresses map to a file preview
 * target, and simple page addresses map to a Workbench page kind.
 */
export function resolveResource(address) {
  if (typeof address !== 'string') return null;
  if (address.startsWith(FILE_ADDRESS)) {
    const encoded = address.slice(FILE_ADDRESS.length);
    if (!encoded || encoded.endsWith('/')) return null;
    try {
      const segments = encoded.split('/').map((segment) => decodeURIComponent(segment));
      if (segments.some((segment) => segment === '' || segment === '.' || segment === '..')) {
        return null;
      }
      return { type: 'file', path: segments.join('/') };
    } catch (_) {
      return null;
    }
  }
  if (address.startsWith('soma-resource://')) {
    const raw = address.slice('soma-resource://'.length);
    const kind = PAGE_ALIASES[raw] || raw;
    if (PAGE_KINDS.has(kind)) return { type: 'page', page: kind };
  }
  return null;
}
