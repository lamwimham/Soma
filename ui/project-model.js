/* Pure Project ordering, alias parsing, initial selection, and merge-target helpers. */

export function parseAliases(value) {
  const parts = Array.isArray(value) ? value : String(value || '').split(/[,\n]/);
  const seen = new Set();
  const aliases = [];
  for (const part of parts) {
    const alias = String(part || '').trim();
    if (!alias) continue;
    const key = alias.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    aliases.push(alias);
  }
  return aliases;
}

export function activeProjects(projects) {
  return (Array.isArray(projects) ? projects : []).filter(
    (project) => project && typeof project.project_id === 'string' && project.status !== 'archived',
  );
}

export function projectDisplayName(project, projects) {
  const matches = projects.filter((item) => item.name === project.name);
  if (matches.length < 2) return project.name;
  // 同名项目使用稳定的标识后缀，置顶、搜索和最近使用排序都不会改变标签。
  let length = 6;
  while (matches.some((item) =>
    item.project_id !== project.project_id &&
    item.project_id.slice(-length) === project.project_id.slice(-length)
  )) {
    length++;
  }
  return `${project.name} · ${project.project_id.slice(-length)}`;
}

export function filterProjects(projects, query) {
  const needle = String(query || '').trim().toLowerCase();
  const list = Array.isArray(projects) ? projects : [];
  if (!needle) return list.slice();
  return list.filter((project) => {
    if (!project) return false;
    const haystack = [project.name, project.summary, ...(Array.isArray(project.aliases) ? project.aliases : [])]
      .filter((value) => typeof value === 'string')
      .join('\n')
      .toLowerCase();
    return haystack.includes(needle);
  });
}

function byRecent(left, right) {
  const updated = String(right.updated_at || '').localeCompare(String(left.updated_at || ''));
  if (updated !== 0) return updated;
  return String(left.name || '').localeCompare(String(right.name || ''));
}

export function orderProjects(projects, pinnedIds, query) {
  const pinned = new Set(Array.isArray(pinnedIds) ? pinnedIds : []);
  const filtered = filterProjects(projects, query);
  return {
    pinned: filtered.filter((project) => pinned.has(project.project_id)).sort(byRecent),
    recent: filtered.filter((project) => !pinned.has(project.project_id)).sort(byRecent),
  };
}

export function resolveInitialProjectId(preference, projects) {
  const active = activeProjects(projects);
  if (preference && preference.present) {
    if (preference.projectId === null) return null;
    if (active.some((project) => project.project_id === preference.projectId)) {
      return preference.projectId;
    }
  }
  const fallback = active.find((project) => project.is_default) || active[0];
  return fallback ? fallback.project_id : null;
}

export function mergeTargets(projects, sourceId) {
  return (Array.isArray(projects) ? projects : []).filter(
    (project) =>
      project &&
      project.project_id !== sourceId &&
      project.status !== 'archived',
  );
}
