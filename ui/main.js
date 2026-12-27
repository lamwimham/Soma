/* Soma desktop UI — Rooms (Chat) first slice.
   All application copy comes from the Rust message catalog; the UI only renders
   structured values from IPC and events. Model output, tool bodies, and user
   text are inserted with textContent, never as HTML. */
(() => {
  const tauri = window.__TAURI__ || {};
  const invoke = (command, args = {}) => tauri.core.invoke(command, args);
  const listen = (event, handler) => tauri.event.listen(event, handler);

  const ICONS = {
    check:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7"/></svg>',
    alert:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4 3 20h18z"/><path d="M12 10v4M12 17h.01"/></svg>',
    arrow:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 12h14M13 6l6 6-6 6"/></svg>',
    shield:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3 5 6v5c0 4.5 2.9 8.1 7 10 4.1-1.9 7-5.5 7-10V6z"/><path d="m9.3 12.2 1.9 1.9 3.5-3.7"/></svg>',
    lock:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="5" y="10" width="14" height="10" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3"/></svg>',
    close:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18"/></svg>',
    tool:
      '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14.5 6.5 17 4l3 3-2.5 2.5"/><path d="m11 10 3 3"/><path d="M4 20l6.5-6.5"/><path d="M8 4l5 5"/></svg>',
  };

  const state = {
    messages: {},
    locale: 'en',
    provider: null,
    providerReady: false,
    permissionMode: 'workspace_write',
    serverMessages: [],
    renderedCount: 0,
    busy: false,
    cancelRequested: false,
    workingEl: null,
    streamEl: null,
    streamText: '',
    pendingApproval: null,
    approvalOutcome: null,
    resultsOpen: false,
    memoryOpen: false,
    memoryItems: [],
    memoryQuery: '',
    memoryBusy: false,
    skillsOpen: false,
    skills: [],
    skillsBusy: false,
    mcpOpen: false,
    mcpServers: [],
    mcpBusy: false,
    mcpReading: false,
    mcpConfirmRemove: null,
    mcpOutputs: {},
    mcpSkillFiles: {},
    mcpPromptArgs: {},
    sessionUntil: 0,
    sessionTimer: null,
    previewTrigger: null,
  };

  const $ = (id) => document.getElementById(id);

  function text(key, fallback) {
    const value = state.messages[key];
    return typeof value === 'string' && value.length > 0 ? value : fallback || key;
  }

  function formatText(key, args) {
    return text(key).replace(/\{(\w+)\}/g, (match, name) =>
      Object.prototype.hasOwnProperty.call(args || {}, name) ? String(args[name]) : match,
    );
  }

  async function translate(key, args) {
    try {
      return await invoke('translate', { key, args: args || {} });
    } catch (_) {
      return text(key);
    }
  }

  const PERMISSION_HINT_KEYS = {
    read_only: 'ui.chat.hint.read_only',
    workspace_write: 'ui.chat.hint.workspace_write',
    full_access: 'ui.chat.hint.full_access',
  };

  function renderPermissionMode() {
    const select = $('permissionMode');
    if (select) select.value = state.permissionMode;
    const hint = $('permissionHint');
    if (hint) {
      hint.textContent = text(PERMISSION_HINT_KEYS[state.permissionMode] || PERMISSION_HINT_KEYS.workspace_write);
    }
  }

  function create(tag, className, value) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (value !== undefined && value !== null) node.textContent = value;
    return node;
  }

  function setIcon(node, name) {
    node.innerHTML = ICONS[name] || '';
    return node;
  }

  function shortDigest(value) {
    const digest = String(value || '');
    return digest.length > 16 ? `${digest.slice(0, 16)}…` : digest || '—';
  }

  function sleep(ms) {
    return new Promise((resolve) => setTimeout(resolve, ms));
  }

  function scrollThread() {
    const wrap = $('threadWrap');
    if (!wrap) return;
    requestAnimationFrame(() => {
      wrap.scrollTop = wrap.scrollHeight;
    });
  }

  function updateEmptyState() {
    const hasMessages = $('thread').children.length > 0;
    document.body.classList.toggle('has-messages', hasMessages);
  }

  function applyStaticCopy() {
    document.querySelectorAll('[data-i18n]').forEach((element) => {
      const key = element.dataset.i18n;
      if (typeof state.messages[key] === 'string') element.textContent = state.messages[key];
    });
    document.querySelectorAll('[data-i18n-aria-label]').forEach((element) => {
      const key = element.dataset.i18nAriaLabel;
      if (typeof state.messages[key] === 'string') element.setAttribute('aria-label', state.messages[key]);
    });
    document.querySelectorAll('[data-i18n-placeholder]').forEach((element) => {
      const key = element.dataset.i18nPlaceholder;
      if (typeof state.messages[key] === 'string') element.setAttribute('placeholder', state.messages[key]);
    });
    if (state.locale) document.documentElement.lang = state.locale;
  }

  async function renderProvider() {
    const provider = state.provider || { mode: 'unconfigured', provider_id: '', model_name: '' };
    const box = $('providerStatus');
    box.classList.remove('development');
    let label;
    if (provider.mode === 'configured') {
      label = await translate('ui.provider.configured', { model: provider.model_name || provider.provider_id || '' });
    } else if (provider.mode === 'development') {
      box.classList.add('development');
      label = text('ui.provider.development');
    } else {
      label = text('ui.provider.unconfigured');
    }
    $('providerLabel').textContent = label;
  }

  function updateComposer() {
    const disabled = state.busy || !state.providerReady;
    $('composerInput').disabled = disabled;
    $('sendBtn').disabled = disabled;
    const permissions = $('permissionMode');
    if (permissions) permissions.disabled = state.busy;
    $('composerForm').classList.toggle('busy', state.busy);
  }

  function setBusy(busy) {
    state.busy = !!busy;
    updateComposer();
    updateMcpBusy();
  }

  function focusComposer() {
    if (state.providerReady && !state.busy) {
      $('composerInput').focus({ preventScroll: true });
    }
  }

  /* ---------- setup ---------- */

  function showSetupError(message) {
    const node = $('setupError');
    if (!message) {
      node.hidden = true;
      node.textContent = '';
      return;
    }
    node.hidden = false;
    node.textContent = message;
  }

  function setSetupBusy(busy) {
    $('setupConnect').disabled = busy;
    $('setupEcho').disabled = busy;
    $('setupConnect').textContent = busy ? text('ui.setup.connecting') : text('ui.setup.connect');
  }

  function showSetup() {
    document.body.classList.remove('booting');
    $('app').hidden = true;
    $('setup').hidden = false;
    $('bootError').hidden = true;
    showSetupError('');
    setSetupBusy(false);
    setTimeout(() => {
      const target = $('setupEndpoint');
      if (target) target.focus({ preventScroll: true });
    }, 50);
  }

  function hideSetup() {
    $('setup').hidden = true;
    $('setupKey').value = '';
    showSetupError('');
    setSetupBusy(false);
  }

  async function configureProvider(event) {
    event.preventDefault();
    const endpoint = $('setupEndpoint').value.trim();
    const modelName = $('setupModel').value.trim();
    const providerId = $('setupProvider').value;
    const apiKey = $('setupKey').value.trim();
    if (!apiKey) {
      showSetupError(text('ui.setup.error_key'));
      $('setupKey').focus();
      return;
    }
    if (!endpoint || !modelName) {
      showSetupError(text('ui.setup.error_connect'));
      return;
    }
    showSetupError('');
    setSetupBusy(true);
    try {
      const bootstrap = await invoke('configure_provider', {
        input: {
          endpoint,
          model_name: modelName,
          provider_id: providerId,
          api_key: apiKey,
        },
      });
      await enterApp(bootstrap);
    } catch (_) {
      showSetupError(text('ui.setup.error_connect'));
    } finally {
      setSetupBusy(false);
    }
  }

  async function useDevelopmentProvider() {
    showSetupError('');
    setSetupBusy(true);
    try {
      const bootstrap = await invoke('use_development_provider');
      await enterApp(bootstrap);
    } catch (_) {
      showSetupError(text('ui.setup.error_connect'));
    } finally {
      setSetupBusy(false);
    }
  }

  /* ---------- thread rendering ---------- */

  function appendUserBubble(value) {
    const row = create('div', 'msg user');
    row.append(create('div', 'user-bubble', value));
    $('thread').append(row);
    updateEmptyState();
    scrollThread();
  }

  function toolButton(tool) {
    const isError = tool.outcome === 'error';
    const button = create('button', `tool-line${isError ? ' error' : ''}`);
    button.type = 'button';
    button.title = text('ui.results.view');
    const mark = create('span', 'tool-check');
    setIcon(mark, isError ? 'alert' : 'check');
    button.append(
      mark,
      create('span', '', tool.summary || tool.name || ''),
      create('span', 'tool-name', tool.name || ''),
    );
    button.addEventListener('click', () => openPreview(tool, button));
    return button;
  }

  function appendServerMessage(message) {
    if (!message || typeof message !== 'object') return;
    const thread = $('thread');
    if (message.role === 'user') {
      const row = create('div', 'msg user');
      row.append(create('div', 'user-bubble', typeof message.text === 'string' ? message.text : ''));
      thread.append(row);
      return;
    }
    if (message.role !== 'assistant') return;
    const body = typeof message.text === 'string' ? message.text : '';
    const tools = Array.isArray(message.tool_calls) ? message.tool_calls : [];
    if (!body.trim() && tools.length === 0) return;
    const row = create('div', 'msg assistant');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    if (body.trim()) row.append(create('p', 'answer-text', body));
    if (tools.length) {
      const lines = create('div', 'tool-lines');
      tools.forEach((tool) => lines.append(toolButton(tool)));
      row.append(lines);
    }
    thread.append(row);
  }

  function appendWorking() {
    const row = create('div', 'msg assistant working');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    const line = create('div', 'working-row');
    const spin = create('span', 'spin');
    spin.setAttribute('aria-hidden', 'true');
    const label = create('span', '', text('status.thinking'));
    const stop = create('button', 'stop-btn', text('action.stop'));
    stop.type = 'button';
    stop.setAttribute('aria-label', text('a11y.stop'));
    stop.addEventListener('click', requestCancel);
    line.append(spin, label, stop);
    row.append(line);
    $('thread').append(row);
    state.workingEl = row;
    updateEmptyState();
    scrollThread();
  }

  function removeWorking() {
    if (state.workingEl && state.workingEl.isConnected) state.workingEl.remove();
    state.workingEl = null;
    updateEmptyState();
  }

  function removeStreamingDraft() {
    if (state.streamEl && state.streamEl.isConnected) state.streamEl.remove();
    state.streamEl = null;
    state.streamText = '';
    updateEmptyState();
  }

  function ensureStreamingDraft() {
    if (state.streamEl && state.streamEl.isConnected) return state.streamEl;
    const row = create('div', 'msg assistant streaming');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    row.append(create('p', 'answer-text', ''));
    $('thread').append(row);
    state.streamEl = row;
    state.streamText = '';
    updateEmptyState();
    return row;
  }

  function handleModelStream(event) {
    if (!state.busy || state.cancelRequested) return;
    const payload = event && event.payload ? event.payload : null;
    if (!payload) return;
    if (payload.kind === 'reset') {
      removeStreamingDraft();
      return;
    }
    if (payload.kind !== 'delta' || typeof payload.text !== 'string' || !payload.text) return;
    const row = ensureStreamingDraft();
    state.streamText += payload.text;
    const body = row.querySelector('.answer-text');
    if (body) body.textContent = state.streamText;
    scrollThread();
  }

  function appendNote(value, statsText) {
    const row = create('div', 'msg assistant');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    const note = create('p', 'note-text', value);
    if (statsText) note.append(create('span', 'note-stats', ` · ${statsText}`));
    row.append(note);
    $('thread').append(row);
    updateEmptyState();
    scrollThread();
  }

  function formatTurnStats(stats) {
    if (!stats) return '';
    const rounds = Math.max(0, Number(stats.model_rounds) || 0);
    const tools = Math.max(0, Number(stats.tool_calls) || 0);
    const totalMs = Math.max(0, Number(stats.duration_ms) || 0);
    return formatText('ui.turn.stats', {
      rounds: String(rounds),
      tools: String(tools),
      seconds: (totalMs / 1000).toFixed(1),
    });
  }

  function appendErrorCard(message, withRetry) {
    const row = create('div', 'msg assistant');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    const card = create('div', 'error-card');
    const icon = create('span', 'error-icon');
    setIcon(icon, 'alert');
    const copy = create('div', 'error-copy');
    copy.append(create('strong', '', message || text('error.generic')));
    if (withRetry) copy.append(create('p', '', text('ui.error.retry_hint')));
    card.append(icon, copy);
    if (withRetry) {
      const retry = create('button', 'retry-btn', text('action.retry'));
      retry.type = 'button';
      retry.disabled = state.busy;
      retry.addEventListener('click', () => {
        if (state.busy) return;
        startTurn({ mode: 'retry' });
      });
      card.append(retry);
    }
    row.append(card);
    $('thread').append(row);
    updateEmptyState();
    scrollThread();
  }

  /* ---------- results ---------- */

  function resultOutcomeLabel(outcome) {
    return outcome === 'error' ? text('ui.results.outcome_error') : text('ui.results.outcome_result');
  }

  function collectTools() {
    const tools = [];
    for (const message of state.serverMessages) {
      if (!message || !Array.isArray(message.tool_calls)) continue;
      for (const tool of message.tool_calls) tools.push(tool);
    }
    return tools;
  }

  function artifactButton(tool) {
    const isError = tool.outcome === 'error';
    const button = create('button', 'artifact');
    button.type = 'button';
    button.title = text('ui.results.view');
    const icon = create('span', `artifact-icon${isError ? ' error' : ''}`);
    setIcon(icon, isError ? 'alert' : 'check');
    const info = create('span', 'artifact-info');
    info.append(
      create('span', 'artifact-kind', text('ui.results.kind')),
      create('strong', '', tool.summary || tool.name || ''),
      create('span', 'artifact-meta', `${tool.name || ''} · ${resultOutcomeLabel(tool.outcome)}`),
    );
    const arrow = create('span', 'artifact-arrow');
    setIcon(arrow, 'arrow');
    button.append(icon, info, arrow);
    button.addEventListener('click', () => openPreview(tool, button));
    return button;
  }

  function renderResults(tools) {
    const body = $('resultsBody');
    body.replaceChildren();
    const section = create('section', 'result-section');
    const heading = create('h3', 'result-heading');
    heading.append(document.createTextNode(`${text('ui.results.section')} `));
    heading.append(create('span', '', String(tools.length)));
    section.append(heading);
    if (!tools.length) {
      const empty = create('div', 'results-empty');
      const mark = create('div', 'results-empty-mark');
      setIcon(mark, 'tool');
      empty.append(mark, create('p', '', text('ui.results.empty')));
      section.append(empty);
    } else {
      tools.forEach((tool) => section.append(artifactButton(tool)));
    }
    body.append(section);
  }

  function updateResults() {
    const tools = collectTools();
    $('resultsCount').textContent = String(tools.length);
    $('resultsBtn').setAttribute('aria-label', `${text('a11y.results', 'Results')} · ${tools.length}`);
    renderResults(tools);
  }

  function setResultsOpen(open) {
    state.resultsOpen = !!open;
    if (state.resultsOpen) {
      state.memoryOpen = false;
      $('memoryDrawer').classList.remove('open');
      $('memoryDrawer').setAttribute('aria-hidden', 'true');
      $('memoryBtn').setAttribute('aria-expanded', 'false');
      state.skillsOpen = false;
      $('skillsDrawer').classList.remove('open');
      $('skillsDrawer').setAttribute('aria-hidden', 'true');
      $('skillsBtn').setAttribute('aria-expanded', 'false');
      closeMcpDrawer();
    }
    $('resultsDrawer').classList.toggle('open', state.resultsOpen);
    $('resultsDrawer').setAttribute('aria-hidden', state.resultsOpen ? 'false' : 'true');
    $('resultsBtn').setAttribute('aria-expanded', state.resultsOpen ? 'true' : 'false');
  }

  /* ---------- memory ---------- */

  function showMemoryError(message) {
    const node = $('memoryError');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function showMemoryStatus(message) {
    const node = $('memoryStatus');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function updateMemoryBusy() {
    document.querySelectorAll('.memory-submit').forEach((button) => {
      button.disabled = state.memoryBusy;
    });
  }

  function memoryErrorText(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    return text('error.generic');
  }

  function formatMemoryTime(value) {
    if (!value) return '—';
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return String(value);
    try {
      return date.toLocaleString(state.locale || 'en');
    } catch (_) {
      return String(value);
    }
  }

  function renderMemoryList() {
    const list = $('memoryList');
    list.replaceChildren();
    if (!state.memoryItems.length) {
      const key = state.memoryQuery ? 'ui.memory_empty' : 'ui.memory.initial';
      list.append(create('div', 'memory-empty', text(key)));
      return;
    }
    state.memoryItems.forEach((item) => list.append(memoryCard(item)));
  }

  function memoryDetailElement(item) {
    const detail = create('div', 'memory-detail');
    const rows = [
      [text('ui.memory.id'), item.memory_id || '—'],
      [text('ui.memory.source'), item.source_ref || '—'],
      [text('ui.memory.updated'), formatMemoryTime(item.updated_at)],
    ];
    rows.forEach(([label, value]) => {
      detail.append(
        create('span', 'memory-detail-label', label),
        create('span', 'memory-detail-value', value),
      );
    });
    return detail;
  }

  async function inspectMemory(item, article, button) {
    const existing = article.querySelector('.memory-detail');
    if (existing) {
      existing.remove();
      button.textContent = text('action.inspect');
      return;
    }
    button.disabled = true;
    try {
      const detail = await invoke('memory_inspect', { memoryId: item.memory_id });
      if (!article.isConnected) return;
      article.append(memoryDetailElement(detail && typeof detail === 'object' ? detail : item));
      button.textContent = text('ui.memory.hide');
    } catch (error) {
      showMemoryError(memoryErrorText(error));
    } finally {
      button.disabled = false;
    }
  }

  function memoryCard(item) {
    const article = create('article', 'memory-item');
    const head = create('div', 'memory-item-head');
    head.append(
      create('span', 'memory-kind', item.kind || 'fact'),
      create('span', 'memory-time', formatMemoryTime(item.updated_at)),
    );
    article.append(head, create('p', 'memory-content', item.content || ''));

    const actions = create('div', 'memory-actions');
    const inspect = create('button', 'memory-action', text('action.inspect'));
    inspect.type = 'button';
    inspect.addEventListener('click', () => inspectMemory(item, article, inspect));
    const remove = create('button', 'memory-action', text('action.delete'));
    remove.type = 'button';
    remove.addEventListener('click', async () => {
      if (remove.dataset.armed !== 'true') {
        remove.dataset.armed = 'true';
        remove.classList.add('danger');
        remove.textContent = text('ui.memory.confirm_delete');
        return;
      }
      remove.disabled = true;
      try {
        await invoke('memory_delete', { memoryId: item.memory_id });
        state.memoryItems = state.memoryItems.filter((entry) => entry.memory_id !== item.memory_id);
        showMemoryError('');
        showMemoryStatus(text('memory.deleted'));
        renderMemoryList();
      } catch (error) {
        remove.disabled = false;
        showMemoryError(memoryErrorText(error));
      }
    });
    actions.append(inspect, remove);
    article.append(actions);
    return article;
  }

  async function loadMemories(query) {
    if (state.memoryBusy) return;
    state.memoryBusy = true;
    updateMemoryBusy();
    showMemoryError('');
    try {
      const matches = await invoke('memory_search', { query, limit: 20 });
      state.memoryQuery = query;
      state.memoryItems = Array.isArray(matches) ? matches : [];
      renderMemoryList();
    } catch (error) {
      showMemoryError(memoryErrorText(error));
    } finally {
      state.memoryBusy = false;
      updateMemoryBusy();
    }
  }

  function searchMemory(event) {
    event.preventDefault();
    const query = $('memorySearchInput').value.trim();
    if (!query) {
      showMemoryError(text('ui.memory.need_query'));
      return;
    }
    showMemoryStatus('');
    loadMemories(query);
  }

  async function captureMemory(event) {
    event.preventDefault();
    if (state.memoryBusy) return;
    const input = $('memoryCaptureInput');
    const content = input.value.trim();
    if (!content) {
      showMemoryError(text('ui.memory.need_content'));
      return;
    }
    state.memoryBusy = true;
    updateMemoryBusy();
    showMemoryError('');
    showMemoryStatus('');
    try {
      const created = await invoke('memory_capture', { content });
      input.value = '';
      if (state.memoryQuery) {
        const matches = await invoke('memory_search', {
          query: state.memoryQuery,
          limit: 20,
        });
        state.memoryItems = Array.isArray(matches) ? matches : [];
        renderMemoryList();
      } else if (created) {
        state.memoryItems = [
          created,
          ...state.memoryItems.filter((item) => item.memory_id !== created.memory_id),
        ];
        renderMemoryList();
      }
      showMemoryStatus(text('memory.saved'));
    } catch (error) {
      showMemoryError(memoryErrorText(error));
    } finally {
      state.memoryBusy = false;
      updateMemoryBusy();
    }
  }

  function setMemoryOpen(open) {
    state.memoryOpen = !!open;
    if (state.memoryOpen) {
      state.resultsOpen = false;
      $('resultsDrawer').classList.remove('open');
      $('resultsDrawer').setAttribute('aria-hidden', 'true');
      $('resultsBtn').setAttribute('aria-expanded', 'false');
      state.skillsOpen = false;
      $('skillsDrawer').classList.remove('open');
      $('skillsDrawer').setAttribute('aria-hidden', 'true');
      $('skillsBtn').setAttribute('aria-expanded', 'false');
      closeMcpDrawer();
    }
    $('memoryDrawer').classList.toggle('open', state.memoryOpen);
    $('memoryDrawer').setAttribute('aria-hidden', state.memoryOpen ? 'false' : 'true');
    $('memoryBtn').setAttribute('aria-expanded', state.memoryOpen ? 'true' : 'false');
    if (state.memoryOpen) {
      renderMemoryList();
      $('memorySearchInput').focus({ preventScroll: true });
    }
  }

  /* ---------- skills ---------- */

  function showSkillsError(message) {
    const node = $('skillsError');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function showSkillsStatus(message) {
    const node = $('skillsStatus');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function updateSkillsBusy() {
    $('skillsRefreshBtn').disabled = state.skillsBusy;
  }

  function skillErrorText(error, fallbackKey) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    return text(fallbackKey || 'error.generic');
  }

  function renderSkillsList() {
    const list = $('skillsList');
    list.replaceChildren();
    if (!state.skills.length) {
      list.append(create('div', 'memory-empty', text('ui.skill_empty')));
      return;
    }
    state.skills.forEach((skill) => list.append(skillCard(skill)));
  }

  async function inspectSkill(skill, article, button) {
    const existing = article.querySelector('.skill-detail');
    if (existing) {
      existing.remove();
      button.textContent = text('action.inspect');
      return;
    }
    button.disabled = true;
    try {
      const detail = await invoke('skill_content', {
        skillId: skill.id,
        scope: skill.scope,
      });
      if (!article.isConnected) return;
      const node = create('div', 'skill-detail');
      const rows = [
        [text('ui.skills.scope'), detail.scope || skill.scope || '—'],
        [text('ui.skills.version'), detail.version || '—'],
        [text('ui.skills.digest'), detail.content_digest || '—'],
      ];
      rows.forEach(([label, value]) => {
        node.append(
          create('span', 'skill-detail-label', label),
          create('span', 'skill-detail-value', value),
        );
      });
      node.append(create('div', 'skill-body-label', text('ui.skills.body')));
      node.append(create('pre', 'skill-body', detail.content || ''));
      article.append(node);
      button.textContent = text('action.hide');
      showSkillsError('');
    } catch (error) {
      showSkillsError(skillErrorText(error, 'ui.skills.load_failed'));
    } finally {
      button.disabled = false;
    }
  }

  function skillCard(skill) {
    const article = create('article', 'skill-item');
    const head = create('div', 'skill-item-head');
    head.append(
      create('div', 'skill-name', skill.name || skill.id || ''),
      create('span', 'skill-scope', skill.scope || ''),
    );
    article.append(head, create('p', 'skill-description', skill.description || '—'));

    const meta = create('div', 'skill-meta');
    if (skill.version) {
      meta.append(create('span', '', `${text('ui.skills.version')} ${skill.version}`));
    }
    if (skill.id) meta.append(create('span', '', skill.id));
    if (skill.content_digest) {
      meta.append(
        create(
          'span',
          '',
          `${text('ui.skills.digest')} ${String(skill.content_digest).slice(0, 12)}`,
        ),
      );
    }
    article.append(meta);

    const actions = create('div', 'skill-actions');
    const inspect = create('button', 'memory-action', text('action.inspect'));
    inspect.type = 'button';
    inspect.addEventListener('click', () => inspectSkill(skill, article, inspect));
    actions.append(inspect);
    article.append(actions);
    return article;
  }

  async function loadSkills(refresh) {
    if (state.skillsBusy) return;
    state.skillsBusy = true;
    updateSkillsBusy();
    showSkillsError('');
    showSkillsStatus('');
    try {
      const items = await invoke(refresh ? 'refresh_skills' : 'list_skills');
      state.skills = Array.isArray(items) ? items : [];
      renderSkillsList();
      if (refresh) showSkillsStatus(text('ui.skills.refreshed'));
    } catch (error) {
      showSkillsError(
        skillErrorText(error, refresh ? 'ui.skills.refresh_failed' : 'error.generic'),
      );
    } finally {
      state.skillsBusy = false;
      updateSkillsBusy();
    }
  }

  function setSkillsOpen(open) {
    state.skillsOpen = !!open;
    if (state.skillsOpen) {
      state.resultsOpen = false;
      $('resultsDrawer').classList.remove('open');
      $('resultsDrawer').setAttribute('aria-hidden', 'true');
      $('resultsBtn').setAttribute('aria-expanded', 'false');
      state.memoryOpen = false;
      $('memoryDrawer').classList.remove('open');
      $('memoryDrawer').setAttribute('aria-hidden', 'true');
      $('memoryBtn').setAttribute('aria-expanded', 'false');
      closeMcpDrawer();
    }
    $('skillsDrawer').classList.toggle('open', state.skillsOpen);
    $('skillsDrawer').setAttribute('aria-hidden', state.skillsOpen ? 'false' : 'true');
    $('skillsBtn').setAttribute('aria-expanded', state.skillsOpen ? 'true' : 'false');
    if (state.skillsOpen) {
      showSkillsStatus('');
      renderSkillsList();
      loadSkills(false);
      $('skillsClose').focus({ preventScroll: true });
    }
  }

  /* ---------- MCP ---------- */

  function closeMcpDrawer() {
    state.mcpOpen = false;
    $('mcpDrawer').classList.remove('open');
    $('mcpDrawer').setAttribute('aria-hidden', 'true');
    $('mcpBtn').setAttribute('aria-expanded', 'false');
  }

  function showMcpError(message) {
    const node = $('mcpError');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function updateMcpBusy() {
    const disabled = state.mcpBusy || state.busy;
    const refresh = $('mcpRefreshBtn');
    if (refresh) refresh.disabled = disabled;
    document.querySelectorAll('.mcp-action, .mcp-read, .mcp-file').forEach((button) => {
      button.disabled = disabled;
    });
  }

  function mcpErrorText(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    return text('ui.mcp.error');
  }

  function mcpStateLabel(value) {
    return text(`ui.mcp.state.${value}`, value || '—');
  }

  function mcpKindLabel(value) {
    return text(`ui.mcp.kind.${value}`, value || '—');
  }

  function mcpOutputKey(serverId, kind, name) {
    return JSON.stringify([serverId, kind, name]);
  }

  function mcpPromptArgsKey(serverId, name) {
    return JSON.stringify([serverId, 'prompt-args', name]);
  }

  function mcpSkillFileKey(serverId, skill, path) {
    return JSON.stringify([serverId, 'skill-file', skill, path]);
  }

  function pruneMcpOutputs() {
    const valid = new Set();
    const skills = new Set();
    state.mcpServers.forEach((server) => {
      const capabilities =
        server.catalog && Array.isArray(server.catalog.capabilities)
          ? server.catalog.capabilities
          : [];
      capabilities.forEach((capability) => {
        valid.add(mcpOutputKey(server.id, capability.kind, capability.name));
        if (capability.kind === 'skill') skills.add(JSON.stringify([server.id, capability.name]));
      });
    });
    Object.keys(state.mcpOutputs).forEach((key) => {
      if (!valid.has(key)) delete state.mcpOutputs[key];
    });
    Object.keys(state.mcpSkillFiles).forEach((key) => {
      try {
        const parts = JSON.parse(key);
        if (!skills.has(JSON.stringify([parts[0], parts[2]]))) delete state.mcpSkillFiles[key];
      } catch (_) {
        delete state.mcpSkillFiles[key];
      }
    });
    Object.keys(state.mcpPromptArgs).forEach((key) => {
      try {
        const parts = JSON.parse(key);
        if (!valid.has(mcpOutputKey(parts[0], 'prompt', parts[2]))) {
          delete state.mcpPromptArgs[key];
        }
      } catch (_) {
        delete state.mcpPromptArgs[key];
      }
    });
  }

  async function finishMcpRead() {
    state.mcpReading = false;
    state.mcpBusy = false;
    state.approvalOutcome = null;
    setBusy(false);
    finalizeApprovalCards();
    updateMcpBusy();
    await refreshSession();
  }

  async function readMcpCapability(server, capability, actions) {
    if (state.busy || state.mcpBusy) return;
    let args = {};
    if (capability.kind === 'prompt') {
      const input = actions ? actions.querySelector('.mcp-args') : null;
      const raw = input ? input.value.trim() : '{}';
      try {
        args = raw ? JSON.parse(raw) : {};
      } catch (_) {
        showMcpError(text('ui.mcp.arguments_invalid'));
        return;
      }
      if (!args || typeof args !== 'object' || Array.isArray(args)) {
        showMcpError(text('ui.mcp.arguments_invalid'));
        return;
      }
    }
    let command = null;
    let payload = null;
    if (capability.kind === 'resource') {
      command = 'mcp_read_resource';
      payload = { serverId: server.id, uri: capability.name };
    } else if (capability.kind === 'prompt') {
      command = 'mcp_get_prompt';
      payload = { serverId: server.id, name: capability.name, arguments: args };
    } else if (capability.kind === 'skill') {
      command = 'mcp_load_remote_skill';
      payload = { serverId: server.id, name: capability.name };
    }
    if (!command) return;
    state.mcpBusy = true;
    state.mcpReading = true;
    state.approvalOutcome = null;
    showMcpError('');
    setBusy(true);
    try {
      const result = await invoke(command, payload);
      state.mcpOutputs[mcpOutputKey(server.id, capability.kind, capability.name)] = result;
      renderMcpList();
    } catch (error) {
      showMcpError(mcpErrorText(error));
    } finally {
      await finishMcpRead();
    }
  }

  async function readMcpSkillFile(server, skill, path) {
    if (state.busy || state.mcpBusy) return;
    state.mcpBusy = true;
    state.mcpReading = true;
    state.approvalOutcome = null;
    showMcpError('');
    setBusy(true);
    try {
      const result = await invoke('mcp_read_remote_skill_file', {
        serverId: server.id,
        name: skill,
        path,
      });
      state.mcpSkillFiles[mcpSkillFileKey(server.id, skill, path)] = result;
      renderMcpList();
    } catch (error) {
      showMcpError(mcpErrorText(error));
    } finally {
      await finishMcpRead();
    }
  }

  function mcpServerMeta(catalog) {
    const meta = create('div', 'mcp-meta');
    const rows = [
      [
        text('ui.mcp.server'),
        `${catalog.server_name || '—'} · ${text('ui.mcp.version')} ${catalog.server_version || '—'}`,
      ],
      [text('ui.mcp.transport'), catalog.transport || '—'],
    ];
    rows.forEach(([label, value]) => {
      meta.append(
        create('span', 'mcp-meta-label', label),
        create('span', 'mcp-meta-value', value),
      );
    });
    return meta;
  }

  function mcpCapabilityOutput(server, capability) {
    const output = state.mcpOutputs[mcpOutputKey(server.id, capability.kind, capability.name)];
    if (!output) return null;
    const wrap = create('div', 'mcp-output');
    if (capability.kind === 'resource') {
      const items = Array.isArray(output.items) ? output.items : [];
      if (!items.length) wrap.append(create('p', 'mcp-no-caps', text('ui.mcp.no_content')));
      items.forEach((item) => {
        if (item.kind === 'text') {
          const meta = [item.uri, item.mime_type].filter(Boolean).join(' · ');
          if (meta) wrap.append(create('div', 'mcp-output-meta', meta));
          wrap.append(create('pre', 'mcp-output-text', item.text || ''));
        } else if (item.kind === 'binary') {
          wrap.append(
            create(
              'p',
              'mcp-output-note',
              formatText('ui.mcp.binary_item', { bytes: item.bytes || 0 }),
            ),
          );
        } else {
          wrap.append(create('p', 'mcp-output-note', text('ui.mcp.unsupported_item')));
        }
      });
      if (output.truncated) wrap.append(create('p', 'mcp-output-note', text('ui.mcp.truncated')));
      return wrap;
    }
    if (capability.kind === 'prompt') {
      const messages = Array.isArray(output.messages) ? output.messages : [];
      wrap.append(create('div', 'mcp-output-title', text('ui.mcp.messages')));
      if (!messages.length) wrap.append(create('p', 'mcp-no-caps', text('ui.mcp.no_content')));
      messages.forEach((message) => {
        const block = create('div', 'mcp-message');
        block.append(
          create('span', 'mcp-message-role', message.role || '—'),
          create('pre', 'mcp-output-text', message.text || ''),
        );
        wrap.append(block);
      });
      if (output.truncated) wrap.append(create('p', 'mcp-output-note', text('ui.mcp.truncated')));
      return wrap;
    }
    if (capability.kind === 'skill') {
      const skill = output.skill || {};
      const skillName = skill.name || capability.name;
      wrap.append(
        create(
          'div',
          'mcp-output-title',
          `${skillName} · ${text('ui.mcp.version')} ${skill.version || '—'}`,
        ),
      );
      if (skill.description) wrap.append(create('p', 'mcp-cap-desc', skill.description));
      wrap.append(
        create('div', 'mcp-output-title', text('ui.mcp.instructions')),
        create('pre', 'mcp-output-text', output.instructions || ''),
      );
      if (output.truncated) wrap.append(create('p', 'mcp-output-note', text('ui.mcp.truncated')));
      wrap.append(create('div', 'mcp-output-title', text('ui.mcp.files')));
      const files = Array.isArray(skill.files) ? skill.files : [];
      if (!files.length) wrap.append(create('p', 'mcp-no-caps', text('ui.mcp.no_content')));
      files.forEach((file) => {
        const fileRow = create('div', 'mcp-skill-file');
        const button = create('button', 'mcp-file', text('ui.mcp.read_file'));
        button.type = 'button';
        button.disabled = state.mcpBusy || state.busy;
        button.addEventListener('click', () => readMcpSkillFile(server, skillName, file.path));
        fileRow.append(button, create('span', 'mcp-file-path', file.path || '—'));
        wrap.append(fileRow);
        const fileOutput = state.mcpSkillFiles[mcpSkillFileKey(server.id, skillName, file.path)];
        if (fileOutput) {
          if (fileOutput.truncated) {
            wrap.append(create('p', 'mcp-output-note', text('ui.mcp.truncated')));
          }
          wrap.append(create('pre', 'mcp-output-text', fileOutput.text || ''));
        }
      });
      return wrap;
    }
    return null;
  }

  function mcpCapabilityAction(server, capability) {
    if (capability.kind === 'prompt') {
      const actionBox = create('div', 'mcp-cap-actions');
      const label = create('label', 'mcp-args-label');
      label.append(create('span', 'mcp-args-title', text('ui.mcp.arguments')));
      const input = create('textarea', 'mcp-args');
      input.rows = 2;
      input.spellcheck = false;
      input.setAttribute('aria-label', text('ui.mcp.arguments'));
      input.value = state.mcpPromptArgs[mcpPromptArgsKey(server.id, capability.name)] || '{}';
      input.addEventListener('input', () => {
        state.mcpPromptArgs[mcpPromptArgsKey(server.id, capability.name)] = input.value;
      });
      label.append(input);
      actionBox.append(label);
      const button = create('button', 'mcp-read', text('ui.mcp.get_prompt'));
      button.type = 'button';
      button.disabled = state.mcpBusy || state.busy;
      button.addEventListener('click', () => readMcpCapability(server, capability, actionBox));
      actionBox.append(button);
      return actionBox;
    }
    let label = null;
    if (capability.kind === 'resource') label = text('ui.mcp.read');
    else if (capability.kind === 'skill') label = text('ui.mcp.load_skill');
    if (!label) return null;
    const actions = create('div', 'mcp-cap-actions');
    const button = create('button', 'mcp-read', label);
    button.type = 'button';
    button.disabled = state.mcpBusy || state.busy;
    button.addEventListener('click', () => readMcpCapability(server, capability, actions));
    actions.append(button);
    return actions;
  }

  function mcpCapabilities(server, catalog) {
    const capabilities = Array.isArray(catalog.capabilities) ? catalog.capabilities : [];
    if (!capabilities.length) return create('p', 'mcp-no-caps', text('ui.mcp.no_capabilities'));
    const section = create('div', 'mcp-capabilities');
    section.append(create('div', 'mcp-cap-title', text('ui.mcp.capabilities')));
    capabilities.forEach((capability) => {
      const row = create('div', 'mcp-capability');
      row.append(
        create('span', 'mcp-kind', mcpKindLabel(capability.kind)),
        create('span', 'mcp-cap-name', capability.name || '—'),
      );
      if (capability.description) row.append(create('p', 'mcp-cap-desc', capability.description));
      const action = mcpCapabilityAction(server, capability);
      if (action) row.append(action);
      const output = mcpCapabilityOutput(server, capability);
      if (output) row.append(output);
      section.append(row);
    });
    return section;
  }

  function mcpAction(server) {
    const actions = create('div', 'mcp-actions');
    if (state.mcpConfirmRemove === server.id) {
      const confirm = create('button', 'mcp-action danger', text('ui.mcp.confirm_remove'));
      confirm.type = 'button';
      confirm.addEventListener('click', () => {
        state.mcpConfirmRemove = null;
        changeMcp(server.id, 'remove');
      });
      const cancel = create('button', 'mcp-action', text('ui.mcp.cancel'));
      cancel.type = 'button';
      cancel.addEventListener('click', () => {
        state.mcpConfirmRemove = null;
        renderMcpList();
      });
      actions.append(confirm, cancel);
      return actions;
    }
    let label = null;
    let command = null;
    if (server.state === 'configured') {
      label = text('ui.mcp.connect');
      command = 'connect';
    } else if (server.state === 'ready') {
      label = text('ui.mcp.disconnect');
      command = 'disconnect';
    } else if (server.state === 'needs_auth' || server.state === 'failed') {
      label = text('ui.mcp.retry');
      command = 'reconnect';
    }
    if (label && command) {
      const button = create('button', 'mcp-action', label);
      button.type = 'button';
      button.addEventListener('click', () => changeMcp(server.id, command));
      actions.append(button);
    }
    const toggle = create(
      'button',
      'mcp-action',
      text(server.state === 'disabled' ? 'ui.mcp.enable' : 'ui.mcp.disable'),
    );
    toggle.type = 'button';
    toggle.addEventListener('click', () => {
      state.mcpConfirmRemove = null;
      changeMcp(server.id, server.state === 'disabled' ? 'enable' : 'disable');
    });
    actions.append(toggle);
    const remove = create('button', 'mcp-action danger', text('ui.mcp.remove'));
    remove.type = 'button';
    remove.addEventListener('click', () => {
      state.mcpConfirmRemove = server.id;
      renderMcpList();
    });
    actions.append(remove);
    return actions;
  }

  function renderMcpList() {
    const list = $('mcpList');
    list.replaceChildren();
    if (!state.mcpServers.length) {
      list.append(create('div', 'memory-empty', text('ui.mcp.empty')));
      return;
    }
    state.mcpServers.forEach((server) => {
      const article = create('article', 'mcp-item');
      const head = create('div', 'mcp-item-head');
      head.append(
        create('span', 'mcp-name', server.id || '—'),
        create('span', `mcp-state state-${server.state}`, mcpStateLabel(server.state)),
      );
      article.append(head);
      if (server.catalog) {
        article.append(mcpServerMeta(server.catalog));
        article.append(mcpCapabilities(server, server.catalog));
      }
      article.append(mcpAction(server));
      list.append(article);
    });
  }

  async function loadMcp() {
    if (state.mcpBusy) return;
    state.mcpBusy = true;
    updateMcpBusy();
    showMcpError('');
    try {
      const items = await invoke('mcp_servers');
      state.mcpServers = Array.isArray(items) ? items : [];
      pruneMcpOutputs();
      renderMcpList();
      const configError = await invoke('mcp_config_error').catch(() => false);
      if (configError) showMcpError(text('ui.mcp.config_error'));
    } catch (error) {
      showMcpError(mcpErrorText(error));
    } finally {
      state.mcpBusy = false;
      updateMcpBusy();
    }
  }

  async function changeMcp(serverId, action) {
    if (state.mcpBusy || state.busy) return;
    state.mcpBusy = true;
    updateMcpBusy();
    showMcpError('');
    const command =
      action === 'connect'
        ? 'mcp_connect'
        : action === 'disconnect'
          ? 'mcp_disconnect'
          : action === 'enable'
            ? 'mcp_enable'
            : action === 'disable'
              ? 'mcp_disable'
              : action === 'remove'
                ? 'mcp_remove'
                : 'mcp_reconnect';
    try {
      const items = await invoke(command, { serverId });
      state.mcpServers = Array.isArray(items) ? items : [];
      state.mcpOutputs = {};
      state.mcpSkillFiles = {};
      state.mcpPromptArgs = {};
      renderMcpList();
    } catch (error) {
      showMcpError(mcpErrorText(error));
      try {
        const items = await invoke('mcp_servers');
        state.mcpServers = Array.isArray(items) ? items : [];
        pruneMcpOutputs();
        renderMcpList();
      } catch (_) {
        // 状态刷新失败时保留原列表，错误消息已经展示。
      }
    } finally {
      state.mcpBusy = false;
      state.mcpConfirmRemove = null;
      updateMcpBusy();
    }
  }

  function setMcpOpen(open) {
    state.mcpOpen = !!open;
    state.mcpConfirmRemove = null;
    if (state.mcpOpen) {
      state.resultsOpen = false;
      $('resultsDrawer').classList.remove('open');
      $('resultsDrawer').setAttribute('aria-hidden', 'true');
      $('resultsBtn').setAttribute('aria-expanded', 'false');
      state.memoryOpen = false;
      $('memoryDrawer').classList.remove('open');
      $('memoryDrawer').setAttribute('aria-hidden', 'true');
      $('memoryBtn').setAttribute('aria-expanded', 'false');
      state.skillsOpen = false;
      $('skillsDrawer').classList.remove('open');
      $('skillsDrawer').setAttribute('aria-hidden', 'true');
      $('skillsBtn').setAttribute('aria-expanded', 'false');
    }
    $('mcpDrawer').classList.toggle('open', state.mcpOpen);
    $('mcpDrawer').setAttribute('aria-hidden', state.mcpOpen ? 'false' : 'true');
    $('mcpBtn').setAttribute('aria-expanded', state.mcpOpen ? 'true' : 'false');
    if (state.mcpOpen) {
      renderMcpList();
      loadMcp();
      $('mcpClose').focus({ preventScroll: true });
    }
  }

  function openPreview(tool, trigger) {
    const body = $('previewBody');
    body.replaceChildren();
    const meta = create('div', 'preview-meta');
    meta.append(create('span', 'preview-kind', text('ui.results.kind')), create('span', '', tool.name || ''));
    const title = create('h3', 'preview-title', tool.summary || tool.name || '');
    title.id = 'previewTitle';
    const grid = create('div', 'preview-grid');
    const rows = [
      [text('ui.results.tool'), tool.name || ''],
      [text('ui.results.call'), tool.call_id || ''],
      [text('ui.results.outcome'), resultOutcomeLabel(tool.outcome)],
      [text('ui.results.summary'), tool.summary || ''],
    ];
    rows.forEach(([label, value]) => {
      grid.append(create('div', 'preview-label', label), create('div', 'preview-value', value));
    });
    body.append(meta, title, grid);
    if (tool.body) {
      let raw = String(tool.body);
      try {
        raw = JSON.stringify(JSON.parse(raw), null, 2);
      } catch (_) {
        // Raw tool errors are short stable codes; show them unchanged.
      }
      body.append(
        create('p', 'preview-raw-label', text('ui.results.body')),
        create('pre', 'preview-raw', raw),
      );
    }
    state.previewTrigger = trigger || document.activeElement;
    $('previewModal').hidden = false;
    $('previewClose').focus({ preventScroll: true });
  }

  function closePreview() {
    if ($('previewModal').hidden) return;
    $('previewModal').hidden = true;
    const trigger = state.previewTrigger;
    state.previewTrigger = null;
    if (trigger && trigger.isConnected) trigger.focus({ preventScroll: true });
  }

  /* ---------- approval cards ---------- */

  function findApprovalCard(requestId) {
    for (const card of document.querySelectorAll('.approval')) {
      if (card.dataset.requestId === requestId) return card;
    }
    return null;
  }

  function hideApprovalActions(card) {
    for (const selector of ['.approval-actions', '.approval-note']) {
      const node = card.querySelector(selector);
      if (node) node.hidden = true;
    }
  }

  function renderApprovalStatus(card, options) {
    const previous = card.querySelector('.approval-status');
    if (previous) previous.remove();
    const status = create('div', 'approval-status');
    if (options.spinner) {
      const spin = create('span', 'spin');
      spin.setAttribute('aria-hidden', 'true');
      status.append(spin);
    } else if (options.icon) {
      const icon = create('span', `status-icon ${options.iconClass || 'pending'}`);
      setIcon(icon, options.icon);
      status.append(icon);
    }
    const copy = create('div', 'status-copy');
    if (options.title) copy.append(create('strong', '', options.title));
    if (options.body) copy.append(create('p', '', options.body));
    status.append(copy);
    if (options.action) status.append(options.action);
    card.append(status);
    return status;
  }

  function tryAgainButton() {
    const button = create('button', 'status-action try-again-btn', text('ui.approval.try_again'));
    button.type = 'button';
    button.disabled = state.busy;
    button.addEventListener('click', () => {
      if (state.busy) return;
      startTurn({ mode: 'retry' });
    });
    return button;
  }

  function markApprovalCard(card, outcome, decision) {
    card.dataset.state = outcome === 'approved' ? 'approved' : outcome;
    card.classList.toggle('is-failed', outcome === 'denied' || outcome === 'device_failed' || outcome === 'expired');
    card.classList.toggle('is-stopped', outcome === 'stopped');
    hideApprovalActions(card);
    if (outcome === 'approved') {
      if (decision) card.dataset.decision = decision;
      state.pendingApproval = null;
      renderApprovalStatus(card, {
        icon: 'check',
        iconClass: 'pending',
        title: decision === 'session' ? text('ui.approval.approved_session') : text('ui.approval.approved_once'),
      });
      return;
    }
    if (outcome === 'stopped') {
      state.pendingApproval = null;
      renderApprovalStatus(card, { icon: 'close', iconClass: 'error', title: text('ui.turn.stopped') });
      return;
    }
    state.pendingApproval = null;
    state.approvalOutcome = outcome;
    let titleKey = 'ui.approval.expired_title';
    let bodyKey = 'ui.approval.expired_body';
    if (outcome === 'denied') {
      titleKey = 'ui.approval.denied_title';
      bodyKey = 'ui.approval.denied_body';
    } else if (outcome === 'device_failed') {
      titleKey = 'ui.approval.device_failed_title';
      bodyKey = 'ui.approval.device_failed_body';
    }
    renderApprovalStatus(card, {
      icon: 'close',
      iconClass: 'error',
      title: text(titleKey),
      body: text(bodyKey),
      action: card.dataset.mcpRead ? undefined : tryAgainButton(),
    });
  }

  function finalizeApprovalCards() {
    document.querySelectorAll('.approval').forEach((card) => {
      if (card.dataset.state !== 'approved' || card.dataset.finalized === 'true') return;
      const copy = card.querySelector('.approval-status .status-copy');
      if (copy) {
        const strong = copy.querySelector('strong');
        if (strong) {
          strong.textContent = card.dataset.decision === 'session'
            ? text('ui.approval.allowed_session')
            : text('ui.approval.allowed_once');
        }
      }
      card.dataset.finalized = 'true';
      card.classList.add('is-settled');
    });
  }

  function hasUnresolvedApprovalCard() {
    return Array.from(document.querySelectorAll('.approval')).some((card) =>
      card.dataset.state === 'pending' || card.dataset.state === 'waiting',
    );
  }

  async function waitForApprovalResolution() {
    for (let attempt = 0; attempt < 20; attempt += 1) {
      if (!hasUnresolvedApprovalCard()) return;
      await sleep(50);
    }
  }

  function stopApprovalCards() {
    let found = false;
    document.querySelectorAll('.approval').forEach((card) => {
      if (card.dataset.state === 'pending' || card.dataset.state === 'waiting') {
        markApprovalCard(card, 'stopped');
        found = true;
      }
    });
    state.pendingApproval = null;
    return found;
  }

  function disableApprovalActions(card) {
    card.querySelectorAll('.approval-actions button').forEach((button) => {
      button.disabled = true;
    });
  }

  async function decideApproval(requestId, decision) {
    const card = findApprovalCard(requestId);
    if (!card || card.dataset.state !== 'pending') return;
    disableApprovalActions(card);
    if (decision === 'deny') {
      markApprovalCard(card, 'denied');
    } else {
      card.dataset.state = 'waiting';
      hideApprovalActions(card);
      renderApprovalStatus(card, { spinner: true, title: text('ui.approval.waiting') });
    }
    try {
      await invoke('respond_approval', { request_id: requestId, decision });
    } catch (_) {
      if (card.dataset.state === 'pending' || card.dataset.state === 'waiting') {
        markApprovalCard(card, 'expired');
      }
    }
  }

  async function buildApprovalCard(view) {
    const card = create('div', 'approval');
    card.dataset.requestId = view.request_id;
    card.dataset.state = 'pending';
    card.setAttribute('role', 'group');
    card.setAttribute('aria-label', text('a11y.approval'));

    const head = create('div', 'approval-head');
    const kicker = create('span', 'kicker');
    const shield = create('span', 'kicker-icon');
    setIcon(shield, 'shield');
    kicker.append(shield, document.createTextNode(text('ui.approval.kicker')));
    head.append(kicker);
    if (view.risk) {
      head.append(create('span', 'risk', await translate('ui.approval.risk', { risk: String(view.risk).toUpperCase() })));
    }
    card.append(head);

    const destination = view.destination && view.destination.kind === 'https' && view.destination.endpoint
      ? view.destination.endpoint
      : text('ui.approval.local_destination');
    card.append(create('h3', 'approval-title', text('ui.approval.generic_title')));
    const description = await translate('ui.approval.generic_desc', {
      action: view.action_id || '',
      resource: view.resource || '',
      destination,
    });
    card.append(create('p', 'approval-desc', description));

    const facts = create('div', 'facts');
    const fact = (label, strong, em) => {
      const box = create('div', 'fact');
      box.append(create('span', '', label), create('strong', '', strong));
      if (em) box.append(create('em', '', em));
      facts.append(box);
    };
    fact(text('ui.approval.action'), view.action_id || '');
    fact(text('ui.approval.destination'), destination);
    fact(text('ui.approval.scope'), text(`data_scope.${view.data_scope}`, view.data_scope || ''));
    if (view.plugin) {
      fact(text('ui.approval.plugin'), view.plugin.identity || '');
      fact(text('ui.approval.artifact'), shortDigest(view.plugin.artifact_sha256));
    }
    card.append(facts);

    const note = create('div', 'approval-note');
    const lock = create('span', 'note-icon');
    setIcon(lock, 'lock');
    note.append(lock, create('span', '', text('ui.approval.note')));
    card.append(note);

    const actions = create('div', 'approval-actions');
    const deny = create('button', 'btn-deny', text('ui.approval.deny'));
    deny.type = 'button';
    deny.addEventListener('click', () => decideApproval(view.request_id, 'deny'));
    const session = create('button', 'btn-session', text('ui.approval.allow_session'));
    session.type = 'button';
    session.addEventListener('click', () => decideApproval(view.request_id, 'session'));
    const once = create('button', 'btn-once', text('ui.approval.allow_once'));
    once.type = 'button';
    once.addEventListener('click', () => decideApproval(view.request_id, 'once'));
    actions.append(deny, session, once);
    card.append(actions);

    const details = create('details', 'approval-details');
    details.append(create('summary', '', text('ui.approval.details_summary')));
    const parts = [
      await translate('ui.approval.details', {
        action: view.action_id || '',
        resource: view.resource || '',
        revision: view.policy_revision !== null && view.policy_revision !== undefined ? String(view.policy_revision) : '—',
      }),
    ];
    if (view.binding_sha256) {
      parts.push(await translate('ui.approval.binding', { digest: shortDigest(view.binding_sha256) }));
    }
    details.append(create('p', '', parts.join(' ')));
    card.append(details);
    return card;
  }

  async function dismissApprovalRequest(requestId) {
    // 本轮已被停止或已结束：回一个拒绝让等待中的宿主尽快 fail closed，避免挂到超时。
    try {
      await invoke('respond_approval', { request_id: requestId, decision: 'deny' });
    } catch (_) {
      // 请求已过期或被清理时忽略；宿主会自行 fail closed。
    }
  }

  async function handleApprovalRequested(event) {
    const view = event && event.payload ? event.payload : null;
    if (!view || !view.request_id) return;
    if (state.cancelRequested || !state.busy) {
      await dismissApprovalRequest(view.request_id);
      return;
    }
    removeStreamingDraft();
    removeWorking();
    const card = await buildApprovalCard(view);
    if (state.mcpReading) card.dataset.mcpRead = 'true';
    if (state.cancelRequested || !state.busy) {
      // 用户在卡片构建期间已经停止本轮：不显示过期的审批请求。
      await dismissApprovalRequest(view.request_id);
      return;
    }
    const row = create('div', 'msg assistant approval-msg');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    row.append(card);
    $('thread').append(row);
    state.pendingApproval = { id: view.request_id, card };
    updateEmptyState();
    scrollThread();
    const first = card.querySelector('.btn-deny');
    if (first) first.focus({ preventScroll: true });
  }

  function handleApprovalResolved(event) {
    const payload = event && event.payload ? event.payload : null;
    if (!payload || !payload.request_id) return;
    const card = findApprovalCard(payload.request_id);
    if (!card) return;
    if (state.pendingApproval && state.pendingApproval.id === payload.request_id) state.pendingApproval = null;
    if (card.dataset.state === 'stopped') return;
    const outcome = payload.outcome;
    if (outcome === 'approved') {
      markApprovalCard(card, 'approved', payload.decision || 'once');
    } else {
      markApprovalCard(card, outcome || 'expired');
    }
  }

  /* ---------- session chip ---------- */

  function stopSessionTimer() {
    if (state.sessionTimer) {
      clearInterval(state.sessionTimer);
      state.sessionTimer = null;
    }
  }

  function renderSessionChip() {
    const box = $('sessionChip');
    if (!state.sessionUntil || state.sessionUntil <= Date.now()) {
      state.sessionUntil = 0;
      stopSessionTimer();
      box.hidden = true;
      box.replaceChildren();
      return;
    }
    box.hidden = false;
    let pill = box.querySelector('.session-pill');
    if (!pill) {
      box.replaceChildren();
      pill = create('div', 'session-pill');
      const dot = create('span', 'session-dot');
      dot.setAttribute('aria-hidden', 'true');
      const label = create('span', '', text('ui.approval.session_chip'));
      const sep = create('span', 'session-sep', '·');
      const time = create('span', 'session-time', '');
      const revoke = create('button', 'session-revoke', text('ui.approval.session_revoke'));
      revoke.type = 'button';
      revoke.addEventListener('click', revokeSession);
      pill.append(dot, label, sep, time, revoke);
      box.append(pill);
    }
    const left = Math.max(0, Math.ceil((state.sessionUntil - Date.now()) / 1000));
    const display = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`;
    pill.querySelector('.session-time').textContent = display;
  }

  function applySession(until) {
    stopSessionTimer();
    const parsed = until ? Date.parse(until) : 0;
    state.sessionUntil = Number.isFinite(parsed) ? parsed : 0;
    renderSessionChip();
    if (state.sessionUntil > Date.now()) state.sessionTimer = setInterval(renderSessionChip, 1000);
  }

  async function refreshSession() {
    try {
      applySession(await invoke('approval_session'));
    } catch (_) {
      applySession(null);
    }
  }

  async function revokeSession() {
    const button = document.querySelector('.session-revoke');
    if (button) button.disabled = true;
    try {
      await invoke('revoke_approval_session');
    } catch (_) {
      // 撤销失败时重新读取状态，避免界面显示与实际会话授权不一致。
    }
    await refreshSession();
  }

  /* ---------- turn lifecycle ---------- */

  function disableRetryButtons() {
    document.querySelectorAll('.try-again-btn, .retry-btn').forEach((button) => {
      button.disabled = true;
    });
  }

  async function requestCancel() {
    if (!state.busy || state.cancelRequested) return;
    state.cancelRequested = true;
    const stop = document.querySelector('.working .stop-btn');
    if (stop) {
      stop.disabled = true;
      stop.textContent = text('ui.turn.stopping');
    }
    // 发送与取消命令可能并发；若本轮尚未安装取消句柄，短暂重试而不是静默失败。
    for (let attempt = 0; attempt < 20 && state.busy; attempt += 1) {
      try {
        if (await invoke('cancel_turn')) return;
      } catch (_) {
        // 重试结束后仍以服务端返回的回合状态为准。
      }
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    if (state.busy) {
      // 无法安装取消句柄时恢复按钮，允许再次尝试并继续显示后续输出。
      state.cancelRequested = false;
      const retry = document.querySelector('.working .stop-btn');
      if (retry) {
        retry.disabled = false;
        retry.textContent = text('action.stop');
      }
    }
  }

  async function startTurn(options) {
    if (state.busy) return;
    const mode = options.mode;
    const outgoing = mode === 'send' ? (options.text || '').trim() : null;
    if (mode === 'send' && !outgoing) return;
    state.approvalOutcome = null;
    state.cancelRequested = false;
    removeStreamingDraft();
    disableRetryButtons();
    // 旧回执上的 Try again 只对最近一次执行有效；开始新一轮后移除，避免重试到过期执行。
    document.querySelectorAll('.approval .try-again-btn').forEach((button) => button.remove());
    document.querySelectorAll('.error-card').forEach((card) => {
      const row = card.closest('.msg');
      if (row) row.remove();
    });
    if (mode === 'send') appendUserBubble(outgoing);
    setBusy(true);
    appendWorking();
    let turn;
    try {
      if (mode === 'send') {
        turn = await invoke('send_message', { input: outgoing });
      } else {
        turn = await invoke('retry_turn');
      }
    } catch (_) {
      turn = {
        status: 'failed',
        error: { code: 'generic', message: text('error.generic') },
        messages: state.serverMessages.slice(),
      };
    }
    await handleTurnResult(turn, { optimisticUser: mode === 'send' });
  }

  async function handleTurnResult(turn, options) {
    const optimisticUser = !!(options && options.optimisticUser);
    // 取消点击若与正常完成竞态，以服务端已完成为准，避免把成功回合标成停止。
    const cancelled = !!turn && (turn.status === 'cancelled' || (state.cancelRequested && turn.status !== 'completed'));
    if (!cancelled && turn && turn.error) {
      await waitForApprovalResolution();
      document.querySelectorAll('.approval').forEach((card) => {
        if (card.dataset.state === 'pending' || card.dataset.state === 'waiting') {
          markApprovalCard(card, 'expired');
        }
      });
    }
    removeStreamingDraft();
    removeWorking();
    const messages = turn && Array.isArray(turn.messages) ? turn.messages : state.serverMessages;
    const start = state.renderedCount + (optimisticUser ? 1 : 0);
    for (let index = Math.max(0, start); index < messages.length; index += 1) {
      appendServerMessage(messages[index]);
    }
    state.serverMessages = messages;
    state.renderedCount = messages.length;
    updateEmptyState();
    updateResults();

    if (cancelled) {
      const cardStopped = stopApprovalCards();
      if (!cardStopped) appendNote(text('ui.turn.stopped'), formatTurnStats(turn.stats));
    } else {
      const outcome = state.approvalOutcome;
      const explainedByApproval = outcome === 'denied' || outcome === 'device_failed' || outcome === 'expired';
      if (turn.error) {
        if (!explainedByApproval) appendErrorCard(turn.error.message || text('error.generic'), true);
      } else if (turn.status === 'timed_out') {
        appendErrorCard(text('error.timeout'), true);
      } else if (turn.status === 'interrupted') {
        appendErrorCard(text('error.interrupted'), true);
      } else if (turn.status === 'failed') {
        appendErrorCard(text('error.generic'), true);
      }
      finalizeApprovalCards();
    }
    document.querySelectorAll('.approval').forEach((card) => {
      if (card.dataset.state !== 'pending' && card.dataset.state !== 'waiting') {
        card.classList.add('is-settled');
      }
    });
    state.approvalOutcome = null;
    setBusy(false);
    await refreshSession();
    document.querySelectorAll('.try-again-btn, .retry-btn').forEach((button) => {
      button.disabled = false;
    });
    if (!state.cancelRequested) focusComposer();
  }

  /* ---------- boot & history ---------- */

  function applyBootstrap(bootstrap) {
    state.messages = bootstrap && bootstrap.messages ? bootstrap.messages : {};
    state.locale = bootstrap && bootstrap.locale ? bootstrap.locale : 'en';
    state.provider = bootstrap && bootstrap.provider ? bootstrap.provider : null;
    state.providerReady = !!(state.provider && (state.provider.mode === 'configured' || state.provider.mode === 'development'));
    state.permissionMode = bootstrap && bootstrap.permission_mode ? bootstrap.permission_mode : 'workspace_write';
    applyStaticCopy();
    renderPermissionMode();
    document.body.classList.remove('booting');
  }

  async function loadHistory() {
    try {
      const messages = await invoke('history');
      state.serverMessages = Array.isArray(messages) ? messages : [];
      state.renderedCount = state.serverMessages.length;
      $('thread').replaceChildren();
      state.serverMessages.forEach((message) => appendServerMessage(message));
      updateEmptyState();
      updateResults();
    } catch (_) {
      state.serverMessages = [];
      state.renderedCount = 0;
      $('thread').replaceChildren();
      appendErrorCard(text('error.generic'), false);
      updateEmptyState();
      updateResults();
    }
  }

  async function enterApp(bootstrap) {
    if (bootstrap) applyBootstrap(bootstrap);
    hideSetup();
    $('app').hidden = false;
    $('bootError').hidden = true;
    state.serverMessages = [];
    state.renderedCount = 0;
    state.workingEl = null;
    state.streamEl = null;
    state.streamText = '';
    state.pendingApproval = null;
    state.approvalOutcome = null;
    state.cancelRequested = false;
    state.memoryItems = [];
    state.memoryQuery = '';
    state.memoryBusy = false;
    state.memoryOpen = false;
    $('memorySearchInput').value = '';
    $('memoryCaptureInput').value = '';
    showMemoryError('');
    showMemoryStatus('');
    updateMemoryBusy();
    state.skillsOpen = false;
    state.skills = [];
    state.skillsBusy = false;
    showSkillsError('');
    showSkillsStatus('');
    updateSkillsBusy();
    state.mcpOpen = false;
    state.mcpServers = [];
    state.mcpBusy = false;
    state.mcpReading = false;
    state.mcpConfirmRemove = null;
    state.mcpOutputs = {};
    state.mcpSkillFiles = {};
    state.mcpPromptArgs = {};
    showMcpError('');
    $('thread').replaceChildren();
    document.body.classList.remove('has-messages');
    setResultsOpen(false);
    setMemoryOpen(false);
    setSkillsOpen(false);
    setMcpOpen(false);
    setBusy(false);
    await renderProvider();
    await loadHistory();
    await refreshSession();
    setBusy(false);
    focusComposer();
  }

  async function showBootError() {
    document.body.classList.remove('booting');
    $('app').hidden = true;
    $('setup').hidden = true;
    $('bootError').hidden = false;
    try {
      const message = await invoke('translate', { key: 'ui.boot.failed', args: {} });
      if (message && !message.startsWith('ui.')) $('bootError').querySelector('p').textContent = message;
    } catch (_) {
      // Keep the English fallback from the document.
    }
  }

  function bindEvents() {
    $('setupForm').addEventListener('submit', configureProvider);
    $('setupEcho').addEventListener('click', useDevelopmentProvider);
    $('composerForm').addEventListener('submit', (event) => {
      event.preventDefault();
      if (state.busy || !state.providerReady) return;
      const input = $('composerInput');
      const value = input.value.trim();
      if (!value) return;
      input.value = '';
      startTurn({ mode: 'send', text: value });
    });
    $('composerInput').addEventListener('keydown', (event) => {
      // 显式处理 Enter 发送，避免依赖浏览器的隐式表单提交，并避开输入法组合态。
      if (event.key !== 'Enter' || event.shiftKey || event.isComposing) return;
      event.preventDefault();
      $('composerForm').requestSubmit();
    });
    $('resultsBtn').addEventListener('click', () => setResultsOpen(!state.resultsOpen));
    $('memoryBtn').addEventListener('click', () => setMemoryOpen(!state.memoryOpen));
    $('memoryClose').addEventListener('click', () => setMemoryOpen(false));
    $('memorySearchForm').addEventListener('submit', searchMemory);
    $('memoryCaptureForm').addEventListener('submit', captureMemory);
    $('skillsBtn').addEventListener('click', () => setSkillsOpen(!state.skillsOpen));
    $('skillsClose').addEventListener('click', () => setSkillsOpen(false));
    $('skillsRefreshBtn').addEventListener('click', () => loadSkills(true));
    $('mcpBtn').addEventListener('click', () => setMcpOpen(!state.mcpOpen));
    $('mcpClose').addEventListener('click', () => setMcpOpen(false));
    $('mcpRefreshBtn').addEventListener('click', () => loadMcp());
    $('permissionMode').addEventListener('change', async (event) => {
      const mode = event.target.value;
      if (mode === state.permissionMode) return;
      event.target.disabled = true;
      try {
        await invoke('set_permission_mode', { mode });
        state.permissionMode = mode;
        await refreshSession();
      } catch (_) {
        // 保存失败时回退到已持久化的设置。
      } finally {
        renderPermissionMode();
        updateComposer();
      }
    });
    $('resultsClose').addEventListener('click', () => setResultsOpen(false));
    $('previewClose').addEventListener('click', closePreview);
    $('previewModal').addEventListener('click', (event) => {
      if (event.target === $('previewModal')) closePreview();
    });
    document.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape') return;
      if (!$('previewModal').hidden) {
        closePreview();
      } else if (state.mcpOpen) {
        setMcpOpen(false);
        $('mcpBtn').focus({ preventScroll: true });
      } else if (state.skillsOpen) {
        setSkillsOpen(false);
        $('skillsBtn').focus({ preventScroll: true });
      } else if (state.memoryOpen) {
        setMemoryOpen(false);
        $('memoryBtn').focus({ preventScroll: true });
      } else if (state.resultsOpen) {
        setResultsOpen(false);
        $('resultsBtn').focus({ preventScroll: true });
      }
    });
  }

  async function boot() {
    bindEvents();
    try {
      if (!tauri.core || !tauri.event) throw new Error('Tauri IPC is unavailable');
      await Promise.all([
        listen('approval-requested', handleApprovalRequested),
        listen('approval-resolved', handleApprovalResolved),
        listen('model-stream', handleModelStream),
      ]);
      const bootstrap = await invoke('bootstrap');
      applyBootstrap(bootstrap);
      if (bootstrap.provider && bootstrap.provider.mode === 'unconfigured') {
        showSetup();
      } else {
        await enterApp(null);
      }
    } catch (_) {
      await showBootError();
    }
  }

  boot();
})();
