//! 工作区相对路径规范化：工具结果与桌面视图共用，不触碰文件系统。

/// 规范化工作区相对路径。
///
/// 与工具层的相对路径校验语义一致：拒绝空值、绝对路径、`..`、反斜杠、NUL 和末尾分隔符；
/// 折叠重复斜杠与内部 `.` 段。非法路径返回 `None`，调用方不得把它当作产物归属。
pub fn normalize_relative_path(raw: &str) -> Option<String> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') || raw.ends_with('/') {
        return None;
    }
    let mut segments = Vec::new();
    for (index, segment) in raw.split('/').enumerate() {
        match segment {
            "" if index == 0 => return None,
            "" | "." if index > 0 => continue,
            "." | ".." => return None,
            other => segments.push(other),
        }
    }
    if segments.is_empty() {
        None
    } else {
        Some(segments.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_relative_path;

    #[test]
    fn folds_redundant_segments_and_rejects_escapes() {
        assert_eq!(
            normalize_relative_path("notes/./todo.txt").as_deref(),
            Some("notes/todo.txt")
        );
        assert_eq!(
            normalize_relative_path("notes//todo.txt").as_deref(),
            Some("notes/todo.txt")
        );
        assert_eq!(
            normalize_relative_path("notes/a/./b//c.txt").as_deref(),
            Some("notes/a/b/c.txt")
        );
        assert_eq!(
            normalize_relative_path("scripts/demo.py").as_deref(),
            Some("scripts/demo.py")
        );
        for invalid in [
            "",
            ".",
            "./notes/todo.txt",
            "/notes/todo.txt",
            "../escape.txt",
            "notes/../escape.txt",
            "notes/",
            "notes\\todo.txt",
            "notes/\0todo.txt",
        ] {
            assert_eq!(
                normalize_relative_path(invalid),
                None,
                "path should be rejected: {invalid:?}"
            );
        }
    }
}
