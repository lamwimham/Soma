/* Per-Session/Project UI state and IPC correlation helpers.
   Keeps drafts, busy/stream state, scroll position, and last committed view
   snapshot isolated when the visible Session changes. */

function normalizeId(value) {
  return typeof value === 'string' && value.length > 0 ? value : null;
}

export function normalizeTarget(target) {
  return {
    sessionId: normalizeId(target && target.sessionId),
    projectId: normalizeId(target && target.projectId),
  };
}

export function targetArgs(target) {
  const normalized = normalizeTarget(target);
  const args = {};
  if (normalized.sessionId) args.sessionId = normalized.sessionId;
  if (normalized.projectId) args.projectId = normalized.projectId;
  return args;
}

/** IPC args for turn-starting commands; `inbox` keeps an empty target from matching any project. */
export function turnArgs(target) {
  const normalized = normalizeTarget(target);
  const args = targetArgs(normalized);
  args.inbox = normalized.projectId === null;
  return args;
}

/** Correlation filter for live events: session is required; project must match when known. */
export function eventMatchesTarget(event, target) {
  if (!event || typeof event !== 'object') return false;
  const normalized = normalizeTarget(target);
  if (!normalized.sessionId) return false;
  if (event.session_id !== normalized.sessionId) return false;
  if (normalized.projectId !== null) {
    return normalizeId(event.project_id) === normalized.projectId;
  }
  return true;
}

/** Correlation filter for final IPC responses; stale Session/Project responses are dropped. */
export function responseMatchesTarget(response, target) {
  if (!response || typeof response !== 'object') return false;
  const normalized = normalizeTarget(target);
  if (!normalized.sessionId) return false;
  if (response.session_id !== normalized.sessionId) return false;
  if (normalized.projectId !== null) {
    return normalizeId(response.project_id) === normalized.projectId;
  }
  return true;
}

export function createSessionStore(initialTarget) {
  let active = normalizeTarget(initialTarget);
  const states = new Map();

  function ensure(target) {
    const normalized = normalizeTarget(target);
    const key = normalized.sessionId || '';
    let state = states.get(key);
    if (!state) {
      state = {
        sessionId: normalized.sessionId,
        projectId: normalized.projectId,
        draft: '',
        busy: false,
        cancelRequested: false,
        activeStreamId: null,
        scrollTop: 0,
        messages: [],
        turnMeta: {},
      };
      states.set(key, state);
    } else if (normalized.projectId !== null || state.projectId === null) {
      state.projectId = normalized.projectId;
    }
    return state;
  }

  function activate(target) {
    active = normalizeTarget(target);
    return ensure(active);
  }

  function currentTarget() {
    return { ...active };
  }

  function current() {
    return ensure(active);
  }

  function update(target, patch) {
    const state = ensure(target);
    Object.assign(state, patch);
    return state;
  }

  function setDraft(value, target = active) {
    return update(target, { draft: typeof value === 'string' ? value : '' });
  }

  function setBusy(busy, target = active) {
    const state = ensure(target);
    state.busy = !!busy;
    if (!state.busy) {
      state.cancelRequested = false;
      state.activeStreamId = null;
    }
    return state;
  }

  function setCancelRequested(cancelRequested, target = active) {
    return update(target, { cancelRequested: !!cancelRequested });
  }

  function setActiveStreamId(activeStreamId, target = active) {
    return update(target, {
      activeStreamId: normalizeId(activeStreamId),
    });
  }

  function setScrollTop(scrollTop, target = active) {
    const value = Number.isFinite(scrollTop) ? Math.max(0, scrollTop) : 0;
    return update(target, { scrollTop: value });
  }

  function setMessages(messages, turnMeta = {}, target = active) {
    return update(target, {
      messages: Array.isArray(messages) ? messages.slice() : [],
      turnMeta: turnMeta && typeof turnMeta === 'object' ? { ...turnMeta } : {},
    });
  }

  function completeTurn(target, response) {
    const state = ensure(target);
    state.busy = false;
    state.cancelRequested = false;
    state.activeStreamId = null;
    if (response && Array.isArray(response.messages)) {
      state.messages = response.messages.slice();
    }
    return state;
  }

  return {
    activate,
    currentTarget,
    current,
    get: ensure,
    update,
    setDraft,
    draft: (target = active) => ensure(target).draft,
    setBusy,
    setCancelRequested,
    cancelRequested: (target = active) => ensure(target).cancelRequested,
    setActiveStreamId,
    activeStreamId: (target = active) => ensure(target).activeStreamId,
    setScrollTop,
    scrollTop: (target = active) => ensure(target).scrollTop,
    setMessages,
    completeTurn,
  };
}
