/* Soma desktop UI — conversation-first workspace with Workbench and Control Center.
   All application copy comes from the Rust message catalog; the UI only renders
   structured values from IPC and events. Model output, tool bodies, and user
   text are inserted with textContent, never as HTML. */
import { create, setIcon } from './dom.js';
import { projectConversation } from './conversation-model.js';
import {
  createLiveProcess,
  renderConversation,
  resetConversation,
  revealConversationTool,
} from './conversation.js';
import { updateMarkdown } from './markdown.js';
import { renderQuestionBatch } from './question-batch.js';
import {
  activeProjects,
  mergeTargets,
  orderProjects,
  parseAliases,
  projectDisplayName,
  resolveInitialProjectId,
} from './project-model.js';
import {
  createSessionStore,
  eventMatchesTarget,
  responseMatchesTarget,
  targetArgs,
  turnArgs,
} from './session-state.js';
import { createShell } from './shell.js';
import {
  collectActivityTurns,
  collectArtifacts,
  fileOpenMode,
  resolveResource,
  toolDurationMs,
} from './workbench.js';

const tauri = window.__TAURI__ || {};
const invoke = (command, args = {}) => tauri.core.invoke(command, args);
const listen = (event, handler) => tauri.event.listen(event, handler);

const TOOL_TITLE_KEYS = Object.freeze({
  write_file: 'ui.conversation.tool.write_file',
  run_script: 'ui.conversation.tool.run_script',
  list_scripts: 'ui.conversation.tool.list_scripts',
  ask_question: 'ui.conversation.tool.ask_question',
  memory_search: 'ui.conversation.tool.memory_search',
  memory_propose: 'ui.conversation.tool.memory_propose',
  memory_write: 'ui.conversation.tool.memory_write',
  memory_get: 'ui.conversation.tool.memory_get',
  session_search: 'ui.conversation.tool.session_search',
  session_get: 'ui.conversation.tool.session_get',
  trip_list: 'ui.conversation.tool.trip_list',
  trip_get: 'ui.conversation.tool.trip_get',
  trip_update: 'ui.conversation.tool.trip_update',
  load_skill: 'ui.conversation.tool.load_skill',
  workspace_read: 'ui.conversation.tool.workspace_read',
  workspace_list: 'ui.conversation.tool.workspace_list',
  workspace_glob: 'ui.conversation.tool.workspace_glob',
  workspace_grep: 'ui.conversation.tool.workspace_grep',
});

const state = {
    messages: {},
    locale: 'en',
    provider: null,
    providerReady: false,
    permissionMode: 'workspace_write',
    serverMessages: [],
    turnMeta: {},
    busy: false,
    cancelRequested: false,
    workingEl: null,
    liveProcess: null,
    streamEl: null,
    streamText: '',
    activeStreamId: null,
    memoryItems: [],
    memoryCandidates: [],
    memoryQuery: '',
    memoryScope: { kind: '', id: '' },
    memoryScopes: [],
    memoryBusy: false,
    trips: [],
    selectedTripId: null,
    tripDossier: null,
    tripContract: null,
    tripSuggestions: [],
    tripLoading: false,
    tripEditingItineraryId: null,
    tripEditingBookingId: null,
    skills: [],
    skillsBusy: false,
    mcpServers: [],
    mcpBusy: false,
    mcpConfirmRemove: null,
    mcpOutputs: {},
    mcpSkillFiles: {},
    mcpPromptArgs: {},
    contextCheckpoint: null,
    contextError: '',
    compactedExpanded: false,
    workspaceRoot: '',
    workspaceChanging: false,
    questions: [],
    questionDrafts: {},
    batchDrafts: new Map(),
    batchSaves: new Set(),
    batchErrors: new Map(),
    questionLoad: 0,
    questionContinuations: new Map(),
    hiddenQuestions: new Set(),
    projects: [],
    defaultProjectId: null,
    activeProjectId: null,
    pinnedProjects: [],
    projectSwitcher: null,
  };

  const sessionStore = createSessionStore();
  const filesControllers = new Set();
  const resultsContainers = new Set();
  const activityContainers = new Set();
  const contextContainers = new Set();
  const guideRefreshers = new Set();
  let workspaceToastTimer = null;
  let locatedHighlightTimer = null;
  let activityDetailSeq = 0;
  let projectSelection = 0;
  let activeProjectSelection = 0;
  let projectOverviewRequest = 0;
  const openWith = { path: null, trigger: null };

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

  function sessionTarget() {
    return sessionStore.currentTarget();
  }

  function sessionArgs() {
    return targetArgs(sessionTarget());
  }

  function isActiveTarget(target, selection = activeProjectSelection) {
    if (selection !== activeProjectSelection) return false;
    const active = sessionTarget();
    if (!target || target.sessionId !== active.sessionId) return false;
    if (target.projectId !== null && active.projectId !== null) {
      return target.projectId === active.projectId;
    }
    return true;
  }

  function setActiveStreamId(value) {
    sessionStore.setActiveStreamId(value, sessionTarget());
    state.activeStreamId = value || null;
  }

  function setCancelRequested(value) {
    sessionStore.setCancelRequested(value, sessionTarget());
    state.cancelRequested = !!value;
  }

  function storeSessionMessages(messages, turnMeta = state.turnMeta) {
    sessionStore.setMessages(messages, turnMeta, sessionTarget());
    state.serverMessages = messages;
    state.turnMeta = turnMeta;
  }

  function markdownLabels() {
    return {
      code: text('ui.markdown.code'),
      copy: text('ui.markdown.copy'),
      copied: text('ui.markdown.copied'),
      copyFailed: text('ui.markdown.copy_failed'),
      copyCodeAria: text('a11y.markdown_copy'),
      copyLinkAria: text('a11y.markdown_copy_link'),
      tableAria: text('a11y.markdown_table'),
      image: text('ui.markdown.image'),
      imageAlt: (alt) => formatText('ui.markdown.image_alt', { alt }),
      taskDone: text('a11y.markdown_task_done'),
      taskTodo: text('a11y.markdown_task_todo'),
    };
  }

  function conversationLabels() {
    return {
      worked: text('ui.conversation.worked'),
      working: text('ui.conversation.working'),
      workedFor: (duration) => formatText('ui.conversation.worked_for', { duration }),
      callCount: (count) =>
        formatText(count === 1 ? 'ui.activity.call_count_one' : 'ui.activity.call_count_other', {
          count: String(count),
        }),
      showProcess: text('ui.conversation.show_process'),
      hideProcess: text('ui.conversation.hide_process'),
      thinking: text('ui.conversation.thinking'),
      thought: text('ui.conversation.thought'),
      reasoningDetails: text('a11y.reasoning_details'),
      toolDetails: text('ui.conversation.tool_details'),
      toolPreparing: text('ui.conversation.tool_preparing'),
      toolRunning: text('ui.conversation.tool_running'),
      toolOk: text('ui.conversation.tool_ok'),
      toolStopped: text('ui.conversation.tool_stopped'),
      outcomeResult: text('ui.results.outcome_result'),
      outcomeError: text('ui.results.outcome_error'),
      noOutput: text('ui.activity.no_detail'),
      openFile: text('ui.results.open_file'),
      openResults: text('ui.conversation.open_results'),
      copyReply: text('ui.conversation.copy_reply'),
      copied: text('ui.markdown.copied'),
      copyFailed: text('ui.markdown.copy_failed'),
      cardTool: text('ui.conversation.card_tool'),
      cardSummary: text('ui.conversation.card_summary'),
      cardPath: text('ui.conversation.card_path'),
      cardBytes: text('ui.conversation.card_bytes'),
      cardBytesValue: (bytes) =>
        formatText('ui.conversation.card_bytes_value', { bytes: String(bytes) }),
      cardScript: text('ui.conversation.card_script'),
      cardInterpreter: text('ui.conversation.card_interpreter'),
      cardExitCode: text('ui.conversation.card_exit_code'),
      cardExitUnknown: text('ui.conversation.card_exit_unknown'),
      cardStdout: text('ui.conversation.card_stdout'),
      cardStderr: text('ui.conversation.card_stderr'),
      cardMatches: text('ui.conversation.card_matches'),
      cardMatchCount: (count) =>
        formatText('ui.conversation.card_match_count', { count: String(count) }),
      cardNoMatches: text('ui.conversation.card_no_matches'),
      cardSkill: text('ui.conversation.card_skill'),
      cardScope: text('ui.conversation.card_scope'),
      cardVersion: text('ui.conversation.card_version'),
      cardDescription: text('ui.conversation.card_description'),
      cardDigest: text('ui.conversation.card_digest'),
      cardInstructions: text('ui.conversation.card_instructions'),
      cardDuration: text('ui.conversation.card_duration'),
      cardTruncated: text('ui.conversation.card_truncated'),
      formatDuration: (durationMs) => {
        if (typeof durationMs !== 'number' || !Number.isFinite(durationMs) || durationMs < 0) {
          return '';
        }
        if (durationMs < 1000) {
          return formatText('ui.activity.duration_ms', {
            milliseconds: String(Math.round(durationMs)),
          });
        }
        return formatText('ui.activity.duration_seconds', {
          seconds: (durationMs / 1000).toFixed(1),
        });
      },
      turnLabel: (index) => formatText('ui.activity.turn', { index: String(index) }),
      hookSummary: (count) => formatText('ui.hooks.summary', { count: String(count) }),
      hookAttention: (count) => formatText('ui.hooks.attention', { count: String(count) }),
      hookDetails: text('a11y.hook_runs'),
      hookSourceBuiltin: text('ui.hooks.source.builtin'),
      hookSourceUser: text('ui.hooks.source.user'),
      hookSourcePlugin: text('ui.hooks.source.plugin'),
      hookOutcomeOk: text('ui.hooks.outcome.ok'),
      hookOutcomeDenied: text('ui.hooks.outcome.denied'),
      hookOutcomeFailed: text('ui.hooks.outcome.failed'),
      hookOutcomeSkipped: text('ui.hooks.outcome.skipped'),
      toolTitle: (name) => {
        const key = TOOL_TITLE_KEYS[String(name || '')];
        return key ? text(key) : String(name || '');
      },
    };
  }

  const shell = createShell({
    text,
    createTabContent: (tab) => createWorkbenchTab(tab),
    onControlSection: (section) => {
      activateControlSection(section);
    },
  });

  function renderPermissionMode() {
    for (const id of ['permissionMode', 'composerPermissionMode']) {
      const select = $(id);
      if (select) select.value = state.permissionMode;
    }
    guideRefreshers.forEach((refresh) => refresh());
  }

  function scrollThread() {
    const wrap = $('threadWrap');
    if (!wrap) return;
    requestAnimationFrame(() => {
      wrap.scrollTop = wrap.scrollHeight;
      sessionStore.setScrollTop(wrap.scrollTop);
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
    document.querySelectorAll('[data-i18n-title]').forEach((element) => {
      const key = element.dataset.i18nTitle;
      if (typeof state.messages[key] === 'string') element.setAttribute('title', state.messages[key]);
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

  function hasBlockingQuestion() {
    const questions = Array.isArray(state.questions) ? state.questions : [];
    return questions.some(
      (question) =>
        question &&
        isOpenQuestion(question) &&
        question.blocking &&
        !state.hiddenQuestions.has(questionKey(question)),
    );
  }

  function updateComposer() {
    const blocking = hasBlockingQuestion();
    const inputDisabled = state.busy || !state.providerReady || blocking;
    $('composerInput').disabled = inputDisabled;
    $('thread').querySelectorAll('.question-submit, .question-card:not(.question-batch) .question-skip').forEach((button) => {
      button.disabled = state.busy || !state.providerReady;
    });
    const send = $('sendBtn');
    if (send) {
      send.classList.toggle('is-stop', state.busy);
      send.disabled = state.busy
        ? state.cancelRequested
        : !state.providerReady || blocking;
      const aria = text(
        state.busy
          ? state.cancelRequested
            ? 'ui.turn.stopping'
            : 'a11y.stop'
          : 'a11y.send',
      );
      const title = text(
        state.busy
          ? state.cancelRequested
            ? 'ui.turn.stopping'
            : 'action.stop'
          : 'action.send',
      );
      send.setAttribute('aria-label', aria);
      send.title = title;
    }
    for (const id of ['permissionMode', 'composerPermissionMode']) {
      const permissions = $(id);
      if (permissions) permissions.disabled = state.busy;
    }
    const modelSubmit = $('modelSubmit');
    if (modelSubmit) modelSubmit.disabled = state.busy;
    if ($('workspaceChip')) $('workspaceChip').disabled = state.busy;
    if ($('workspaceChangeBtn')) $('workspaceChangeBtn').disabled = state.busy;
    $('composerForm').classList.toggle('busy', state.busy);
  }

  function setBusy(busy) {
    state.busy = !!busy;
    const target = sessionTarget();
    if (target.sessionId) sessionStore.setBusy(state.busy, target);
    updateComposer();
    updateMcpBusy();
  }

  function focusComposer() {
    if (state.providerReady && !state.busy && !state.projectSwitcher) {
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

  function openWorkspacePath(path) {
    if (!path) return;
    if (fileOpenMode(path) === 'native') openWorkspaceFileNatively(path);
    else shell.openFile(path);
  }

  function conversationActions() {
    return {
      openFile: openWorkspacePath,
      openResults: (callId, path) => {
        if (openResource('soma-resource://results')) revealArtifact(callId, path);
      },
    };
  }

  function ensureLiveProcess() {
    if (state.liveProcess) return state.liveProcess;
    const live = createLiveProcess({
      labels: conversationLabels(),
      markdownLabels: markdownLabels(),
      actions: conversationActions(),
    });
    state.liveProcess = live;
    const thread = $('thread');
    const anchor = state.streamEl && state.streamEl.parentNode === thread ? state.streamEl : null;
    if (anchor) thread.insertBefore(live.element, anchor);
    else thread.appendChild(live.element);
    updateEmptyState();
    return live;
  }

  function removeLiveProcess() {
    if (state.liveProcess && state.liveProcess.element.isConnected) {
      state.liveProcess.element.remove();
    }
    state.liveProcess = null;
  }

  function questionKey(question) {
    return question.batch_id || question.question_id;
  }

  function isOpenQuestion(question) {
    return question.status === 'open' || question.status === 'pending';
  }

  function renderThread() {
    const continuation = state.questionContinuations.get(sessionTarget().sessionId);
    const questions = state.questions
      .filter((question) => !state.hiddenQuestions.has(questionKey(question)))
      .map((question) => ({
        ...question,
        continuing: continuation?.id === questionKey(question) && !continuation.streaming,
        saving: state.batchSaves.has(questionKey(question)),
        error: state.batchErrors.get(questionKey(question)),
      }));
    const turns = projectConversation(state.serverMessages, { turnMeta: state.turnMeta, questions });
    renderConversation($('thread'), turns, {
      labels: conversationLabels(),
      markdownLabels: markdownLabels(),
      actions: conversationActions(),
      renderQuestion: (question) => question.batch_id ? renderBatchCard(question) : renderQuestionCard(question),
    });
    updateEmptyState();
    return turns;
  }

  function questionStatusKey(status) {
    switch (status) {
      case 'answered':
        return 'ui.question.status.answered';
      case 'declined':
        return 'ui.question.status.declined';
      case 'expired':
        return 'ui.question.status.expired';
      case 'cancelled':
        return 'ui.question.status.cancelled';
      default:
        return 'ui.question.status.pending';
    }
  }

  function questionAnswerText(question) {
    const answer = question && question.answer ? question.answer : null;
    if (!answer) return '';
    const parts = [];
    if (typeof answer.option_id === 'string' && answer.option_id) {
      const matched = Array.isArray(question.options)
        ? question.options.find((option) => option && option.id === answer.option_id)
        : null;
      parts.push(matched && typeof matched.label === 'string' ? matched.label : answer.option_id);
    }
    if (typeof answer.text === 'string' && answer.text.trim()) parts.push(answer.text.trim());
    return parts.join('; ');
  }

  function questionErrorMessage(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    if (error && error.code === 'question_expired') return text('error.question_expired');
    if (error && error.code === 'question_not_pending') return text('error.question_not_pending');
    if (error && error.code === 'question_not_found') return text('error.question_not_found');
    return text('ui.question.unavailable');
  }

  function renderQuestionCard(question) {
    const card = create('section', 'question-card');
    card.dataset.questionId = question.question_id;
    card.dataset.status = question.status;
    card.setAttribute(
      'aria-label',
      formatText('a11y.question_card', { prompt: question.prompt || '' }),
    );
    if (question.status !== 'pending') card.classList.add('resolved');
    card.append(create('p', 'question-title', text('ui.question.title')));
    card.append(create('p', 'question-prompt', question.prompt || ''));

    if (question.status !== 'pending') {
      card.append(create('p', 'question-status', text(questionStatusKey(question.status))));
      const answer = questionAnswerText(question);
      if (answer) {
        card.append(
          create(
            'p',
            'question-answer',
            formatText('ui.question.answer_value', { answer }),
          ),
        );
      }
      if (question.continuing) appendQuestionContinuing(card);
      return card;
    }
    if (question.continuing) {
      appendQuestionContinuing(card);
      return card;
    }

    const current = () => state.questionDrafts[question.question_id] || {};
    const draft = current();
    const options = Array.isArray(question.options) ? question.options : [];
    if (options.length) {
      const list = create('div', 'question-options');
      options.forEach((option) => {
        if (!option || typeof option.id !== 'string' || typeof option.label !== 'string') return;
        const button = create('button', 'question-option', option.label);
        button.type = 'button';
        button.dataset.optionId = option.id;
        const selected = draft.optionId === option.id;
        button.setAttribute('aria-pressed', selected ? 'true' : 'false');
        if (selected) button.classList.add('selected');
        if (typeof option.description === 'string' && option.description) {
          button.title = option.description;
        }
        button.addEventListener('click', () => {
          const next = { ...(state.questionDrafts[question.question_id] || {}), optionId: option.id };
          state.questionDrafts[question.question_id] = next;
          list.querySelectorAll('.question-option').forEach((candidate) => {
            const active = candidate.dataset.optionId === option.id;
            candidate.classList.toggle('selected', active);
            candidate.setAttribute('aria-pressed', active ? 'true' : 'false');
          });
        });
        list.append(button);
      });
      card.append(list);
    }

    let input = null;
    if (question.allow_free_text) {
      input = create('input', 'question-input');
      input.type = 'text';
      input.value = typeof draft.text === 'string' ? draft.text : '';
      input.placeholder = text('ui.question.free_text_placeholder');
      input.setAttribute('aria-label', text('a11y.question_answer_input'));
      input.addEventListener('input', () => {
        state.questionDrafts[question.question_id] = {
          ...(state.questionDrafts[question.question_id] || {}),
          text: input.value,
        };
      });
      card.append(input);
    }

    const error = create('p', 'question-error');
    error.hidden = true;
    card.append(error);
    const actions = create('div', 'question-actions');
    const submit = create('button', 'question-submit', text('ui.question.submit'));
    submit.type = 'button';
    const skip = create('button', 'question-skip', text('ui.question.skip'));
    skip.type = 'button';
    const later = create('button', 'question-later', text('ui.question.later'));
    later.type = 'button';
    actions.append(submit, skip, later);
    card.append(actions);

    const runQuestionAction = (command, payload = {}) =>
      startTurn({ mode: 'question', command, payload: { questionId: question.question_id, ...payload } });

    submit.addEventListener('click', () => {
      const latest = state.questionDrafts[question.question_id] || {};
      const optionId = typeof latest.optionId === 'string' && latest.optionId ? latest.optionId : null;
      const textValue = typeof latest.text === 'string' ? latest.text.trim() : '';
      if (!optionId && !textValue) {
        error.hidden = false;
        error.textContent = text('ui.question.required');
        return;
      }
      runQuestionAction(
        'answer_question',
        {
          optionId,
          text: textValue || null,
        },
      );
    });
    skip.addEventListener('click', () => {
      runQuestionAction('decline_question');
    });
    later.addEventListener('click', () => {
      state.hiddenQuestions.add(question.question_id);
      renderQuestions();
    });
    return card;
  }

  function appendQuestionContinuing(card) {
    const status = create('p', 'question-status', text('ui.question.continuing'));
    status.setAttribute('role', 'status');
    card.append(status);
  }

  function renderBatchCard(batch) {
    const input = (answers) => ({ batch_id: batch.batch_id, revision: batch.revision, answers });
    return renderQuestionBatch(batch, {
      draft: batch.status === 'open' && state.batchDrafts.get(batch.batch_id)?.revision === batch.revision
        ? state.batchDrafts.get(batch.batch_id).answers : null,
      onEdit: (answers) => state.batchDrafts.set(batch.batch_id, { revision: batch.revision, answers }),
      onSave: (answers) => saveQuestionBatch(input(answers)),
      onSubmit: (answers) => startTurn({
        mode: 'question', command: 'submit_question_batch', payload: { input: input(answers) },
      }),
      text,
      formatText,
    });
  }

  async function saveQuestionBatch(input) {
    const id = input.batch_id;
    if (state.batchSaves.has(id)) return;
    const target = sessionTarget();
    const selection = activeProjectSelection;
    state.batchSaves.add(id);
    state.batchErrors.delete(id);
    renderQuestions();
    try {
      const updated = await invoke('save_question_batch', { input, ...targetArgs(target) });
      if (!isActiveTarget(target, selection)) return;
      state.questionLoad += 1;
      state.questions = state.questions.map((question) => question.batch_id === id ? updated : question);
      state.batchDrafts.delete(id);
    } catch (failure) {
      if (!isActiveTarget(target, selection)) return;
      state.batchErrors.set(id, questionErrorMessage(failure));
      if (failure?.code === 'question_conflict') state.batchDrafts.delete(id);
      await loadQuestions();
    } finally {
      state.batchSaves.delete(id);
      if (isActiveTarget(target)) {
        renderQuestions();
        await loadQuestions();
      }
    }
  }

  function renderQuestions() {
    renderThread();
    updateComposer();
  }

  async function loadQuestions() {
    const target = sessionTarget();
    const selection = activeProjectSelection;
    const load = ++state.questionLoad;
    const results = await Promise.allSettled([
      invoke('questions', { includeResolved: true, ...targetArgs(target) }),
      invoke('question_batches', targetArgs(target)),
    ]);
    if (!isActiveTarget(target, selection) || load !== state.questionLoad) return;
    const [singles, batches] = results;
    const current = (result, batch) => result.status === 'fulfilled' && Array.isArray(result.value)
      ? result.value
      : state.questions.filter((question) => !!question.batch_id === batch);
    state.questions = [...current(singles, false), ...current(batches, true)];
    renderQuestions();
  }

  function appendOptimisticUser(value) {
    const row = create('div', 'msg user turn-optimistic');
    row.append(create('div', 'user-bubble', value));
    $('thread').append(row);
    updateEmptyState();
    scrollThread();
  }

  function removeOptimisticUser() {
    document.querySelectorAll('.turn-optimistic').forEach((row) => row.remove());
  }

  function workingLabelKey(phase) {
    if (phase === 'stopping') return 'ui.turn.stopping';
    if (phase === 'tool') return 'ui.conversation.status.tool';
    if (phase === 'answering') return 'ui.conversation.status.answering';
    return 'ui.conversation.status.thinking';
  }

  function setWorkingPhase(phase) {
    const label = document.querySelector('.working .working-label');
    if (label) label.textContent = text(workingLabelKey(phase));
  }

  function appendWorking() {
    const row = create('div', 'msg assistant working');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    const line = create('div', 'working-row');
    const spin = create('span', 'spin');
    spin.setAttribute('aria-hidden', 'true');
    const label = create(
      'span',
      'working-label',
      text(workingLabelKey(state.cancelRequested ? 'stopping' : 'thinking')),
    );
    label.setAttribute('role', 'status');
    line.append(spin, label);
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

  function flushStreamingDraftToProcess() {
    if (!state.streamEl && !state.streamText) return;
    const draft = state.streamText;
    if (draft && draft.trim()) {
      ensureLiveProcess().addProcessText(draft);
    }
    removeStreamingDraft();
  }

  function ensureStreamingDraft() {
    if (state.streamEl && state.streamEl.isConnected) return state.streamEl;
    const row = create('div', 'msg assistant streaming');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    row.append(create('div', 'answer-text markdown-body'));
    $('thread').append(row);
    state.streamEl = row;
    state.streamText = '';
    updateEmptyState();
    return row;
  }

  function handleModelStream(event) {
    const payload = event && event.payload ? event.payload : null;
    if (!payload) return;
    if (!eventMatchesTarget(payload, sessionTarget())) return;
    if (!state.busy || state.cancelRequested) return;
    const requestId = typeof payload.request_id === 'string' ? payload.request_id : '';
    if (!requestId) return;
    const continuation = state.questionContinuations.get(sessionTarget().sessionId);
    if (payload.kind === 'reset') {
      setActiveStreamId(requestId);
      if (continuation && !continuation.admitted) {
        continuation.admitted = true;
        void loadQuestions();
      }
      setWorkingPhase('thinking');
      flushStreamingDraftToProcess();
      if (state.liveProcess) state.liveProcess.beginRound();
      return;
    }
    if (!state.activeStreamId || requestId !== state.activeStreamId) return;
    if (payload.kind === 'reasoning_delta') {
      if (typeof payload.text === 'string' && payload.text) {
        setWorkingPhase('thinking');
        flushStreamingDraftToProcess();
        ensureLiveProcess().reasoningDelta(payload.text);
        scrollThread();
      }
      return;
    }
    if (payload.kind === 'tool_started') {
      if (typeof payload.call_id === 'string' && payload.call_id) {
        setWorkingPhase('tool');
        flushStreamingDraftToProcess();
        ensureLiveProcess().toolStarted(payload.call_id, payload.name);
        scrollThread();
      }
      return;
    }
    if (payload.kind === 'tool_finished') {
      if (typeof payload.call_id === 'string' && payload.call_id) {
        setWorkingPhase('thinking');
        ensureLiveProcess().toolFinished(payload);
        scrollThread();
      }
      return;
    }
    if (payload.kind !== 'delta' || typeof payload.text !== 'string' || !payload.text) return;
    if (continuation && !continuation.streaming) {
      continuation.streaming = true;
      renderQuestions();
    }
    setWorkingPhase('answering');
    if (state.liveProcess) state.liveProcess.endReasoning();
    const row = ensureStreamingDraft();
    state.streamText += payload.text;
    const body = row.querySelector('.answer-text');
    if (body) {
      updateMarkdown(body, state.streamText, { streaming: true, labels: markdownLabels() });
    }
    scrollThread();
  }

  function appendNote(value, statsText) {
    const row = create('div', 'msg assistant turn-feedback');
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

  function appendErrorCard(message, withRetry, deepLink) {
    const row = create('div', 'msg assistant turn-feedback');
    row.append(create('span', 'assistant-label', text('app.title', 'Soma')));
    const card = create('div', 'error-card');
    const icon = create('span', 'error-icon');
    setIcon(icon, 'alert');
    const copy = create('div', 'error-copy');
    copy.append(create('strong', '', message || text('error.generic')));
    if (withRetry) copy.append(create('p', '', text('ui.error.retry_hint')));
    card.append(icon, copy);
    if (deepLink) {
      const settings = create('button', 'retry-btn', text('ui.error.open_settings'));
      settings.type = 'button';
      settings.addEventListener('click', () => openResource(deepLink));
      card.append(settings);
    }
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

  function createOutcomeBadge(tool) {
    const isError = !!tool && tool.outcome === 'error';
    return create(
      'span',
      `outcome-badge${isError ? ' is-error' : ''}`,
      resultOutcomeLabel(tool && tool.outcome),
    );
  }

  function workbenchIntro(eyebrowKey, titleKey, subtitleKey) {
    const header = create('header', 'wb-page-intro');
    header.append(
      create('p', 'eyebrow', text(eyebrowKey)),
      create('h2', 'wb-page-title', text(titleKey)),
      create('p', 'wb-page-subtitle', text(subtitleKey)),
    );
    return header;
  }

  function formatToolDuration(tool) {
    const duration = toolDurationMs(tool);
    if (duration === null) return '';
    if (duration < 1000) {
      return formatText('ui.activity.duration_ms', { milliseconds: String(Math.round(duration)) });
    }
    return formatText('ui.activity.duration_seconds', { seconds: (duration / 1000).toFixed(1) });
  }

  function formatToolBody(tool) {
    if (!tool || !tool.body) return '';
    let raw = String(tool.body);
    try {
      raw = JSON.stringify(JSON.parse(raw), null, 2);
    } catch (_) {
      // 原始错误码或被截断的结果按原样展示。
    }
    return raw;
  }

  function collectTools() {
    const tools = [];
    for (const message of state.serverMessages) {
      if (!message || !Array.isArray(message.tool_calls)) continue;
      for (const tool of message.tool_calls) tools.push(tool);
    }
    return tools;
  }

  function artifactKindLabel(kind) {
    return text(kind === 'script' ? 'ui.results.kind_script' : 'ui.results.kind_file');
  }

  function artifactKindIcon(kind) {
    return kind === 'script' ? 'terminal' : 'fileFilled';
  }

  function openArtifact(artifact) {
    if (artifact && artifact.path) openWorkspacePath(artifact.path);
  }

  let artifactRevealTimer = null;

  /** 定位并短暂高亮 Artifacts 条目；按 path 优先、callId 兜底，找不到时停留在列表。 */
  function revealArtifact(callId, path) {
    let target = null;
    for (const container of resultsContainers) {
      const buttons = Array.from(container.querySelectorAll('.artifact'));
      target =
        buttons.find((button) => {
          if (path && button.dataset.artifactPath === path) return true;
          if (!callId) return false;
          return String(button.dataset.callId || '')
            .split(' ')
            .includes(callId);
        }) || null;
      if (target) break;
    }
    if (!target) return false;
    if (typeof target.scrollIntoView === 'function') target.scrollIntoView({ block: 'nearest' });
    if (typeof target.focus === 'function') target.focus({ preventScroll: true });
    target.classList.add('is-located');
    if (artifactRevealTimer) clearTimeout(artifactRevealTimer);
    artifactRevealTimer = setTimeout(() => {
      target.classList.remove('is-located');
      artifactRevealTimer = null;
    }, 1600);
    return true;
  }

  function artifactButton(artifact) {
    const tool = artifact.tool || {};
    const button = create('button', 'artifact');
    button.type = 'button';
    button.title = text('ui.results.open_file');
    button.dataset.callId = (artifact.callIds || [tool.call_id || '']).filter(Boolean).join(' ');
    button.dataset.artifactPath = artifact.path || '';
    button.dataset.artifactKind = artifact.kind;
    const icon = create('span', 'artifact-icon');
    setIcon(icon, artifactKindIcon(artifact.kind));
    const info = create('span', 'artifact-info');
    const top = create('span', 'artifact-top');
    top.append(create('span', 'artifact-kind', artifactKindLabel(artifact.kind)));
    info.append(
      top,
      create('strong', '', artifact.path || tool.name || ''),
      create('span', 'artifact-meta', tool.name || ''),
    );
    const arrow = create('span', 'artifact-arrow');
    setIcon(arrow, 'arrow');
    button.append(icon, info, arrow);
    button.addEventListener('click', () => openArtifact(artifact));
    return button;
  }

  function renderResultsInto(container, artifacts) {
    container.replaceChildren();
    container.append(
      workbenchIntro('ui.results.eyebrow', 'ui.results.title', 'ui.results.subtitle'),
    );
    const section = create('section', 'result-section');
    section.setAttribute(
      'aria-label',
      formatText('a11y.results_count', { count: String(artifacts.length) }),
    );
    const heading = create('h3', 'result-heading');
    heading.append(document.createTextNode(`${text('ui.results.section')} `));
    heading.append(create('span', '', String(artifacts.length)));
    section.append(heading);
    if (!artifacts.length) {
      const empty = create('div', 'results-empty');
      const mark = create('div', 'results-empty-mark');
      setIcon(mark, 'tool');
      empty.append(mark, create('p', '', text('ui.results.empty')));
      section.append(empty);
    } else {
      artifacts.forEach((artifact) => section.append(artifactButton(artifact)));
    }
    container.append(section);
  }

  function findConversationToolLine(callId) {
    if (!callId) return null;
    const thread = $('thread');
    if (!thread) return null;
    return Array.from(thread.querySelectorAll('.tool-line')).find(
      (line) => line.dataset.callId === callId,
    ) || null;
  }

  function revealConversationCall(callId) {
    let line = findConversationToolLine(callId);
    if (!line) return false;
    shell.revealConversation();
    const row = line.closest('.msg[data-message-id]');
    const checkpoint = state.contextCheckpoint;
    const cutoff =
      checkpoint && Number.isFinite(Number(checkpoint.shadowed_to_message_id))
        ? Number(checkpoint.shadowed_to_message_id)
        : null;
    if (
      row &&
      cutoff !== null &&
      Number(row.dataset.messageId) <= cutoff &&
      !state.compactedExpanded
    ) {
      state.compactedExpanded = true;
      syncCompactionBoundary();
    }
    revealConversationTool($('thread'), callId);
    line = findConversationToolLine(callId) || line;
    document.querySelectorAll('.tool-line.is-located').forEach((node) => {
      node.classList.remove('is-located');
    });
    const reduceMotion =
      window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    line.scrollIntoView({ block: 'center', behavior: reduceMotion ? 'auto' : 'smooth' });
    line.classList.add('is-located');
    clearTimeout(locatedHighlightTimer);
    locatedHighlightTimer = setTimeout(() => line.classList.remove('is-located'), 1800);
    if (typeof line.focus === 'function') line.focus({ preventScroll: true });
    return true;
  }

  function renderActivityInto(container) {
    container.replaceChildren();
    container.append(
      workbenchIntro('ui.activity.eyebrow', 'ui.activity.title', 'ui.activity.subtitle'),
    );
    const turns = collectActivityTurns(state.serverMessages);
    if (!turns.length) {
      container.append(create('p', 'files-note activity-empty', text('ui.activity.empty')));
      return;
    }
    const thread = $('thread');
    const conversationCalls = new Set(
      thread
        ? Array.from(thread.querySelectorAll('.tool-line'))
            .map((line) => line.dataset.callId)
            .filter(Boolean)
        : [],
    );
    const timeline = create('div', 'activity-timeline');
    timeline.setAttribute('aria-label', text('a11y.activity_timeline'));
    turns.forEach((turn) => {
      const group = create('section', 'activity-turn');
      const head = create('header', 'activity-turn-head');
      head.append(
        create(
          'span',
          'activity-turn-title',
          formatText('ui.activity.turn', { index: String(turn.index) }),
        ),
      );
      if (turn.createdAt) {
        head.append(create('span', 'activity-turn-time', formatMemoryTime(turn.createdAt)));
      }
      const count = turn.tools.length;
      head.append(
        create(
          'span',
          'activity-turn-count',
          formatText(count === 1 ? 'ui.activity.call_count_one' : 'ui.activity.call_count_other', {
            count: String(count),
          }),
        ),
      );
      group.append(head);
      const steps = create('ol', 'activity-steps');
      turn.tools.forEach((tool, stepIndex) => {
        const item = create('li', 'activity-step');
        const detailId = `activity-detail-${activityDetailSeq}`;
        activityDetailSeq += 1;
        const button = create('button', 'activity-item');
        button.type = 'button';
        button.title = text('ui.activity.detail');
        button.dataset.callId = tool.call_id || '';
        button.setAttribute('aria-expanded', 'false');
        button.setAttribute('aria-controls', detailId);
        const marker = create('span', 'activity-step-marker', String(stepIndex + 1));
        marker.setAttribute('aria-hidden', 'true');
        const body = create('span', 'activity-item-body');
        const top = create('span', 'activity-item-top');
        top.append(
          create('span', 'activity-tool-name', tool.name || ''),
          createOutcomeBadge(tool),
        );
        const duration = formatToolDuration(tool);
        if (duration) top.append(create('span', 'activity-duration', duration));
        body.append(
          top,
          create('strong', 'activity-item-summary', tool.summary || tool.name || ''),
        );
        if (tool.call_id) {
          body.append(
            create(
              'span',
              'activity-item-meta',
              formatText('ui.activity.call', { call: tool.call_id }),
            ),
          );
        }
        const chevron = create('span', 'activity-chevron');
        chevron.setAttribute('aria-hidden', 'true');
        setIcon(chevron, 'chevronDown');
        button.append(marker, body, chevron);

        const detail = create('div', 'activity-detail');
        detail.id = detailId;
        detail.hidden = true;
        detail.setAttribute('role', 'region');
        detail.setAttribute('aria-label', text('ui.activity.detail'));
        const formatted = formatToolBody(tool);
        if (formatted) {
          detail.append(create('pre', 'activity-detail-body', formatted));
        } else {
          detail.append(create('p', 'activity-detail-empty', text('ui.activity.no_detail')));
        }
        if (tool.call_id && conversationCalls.has(tool.call_id)) {
          const actions = create('div', 'activity-detail-actions');
          const locate = create('button', 'activity-locate', text('ui.activity.locate'));
          locate.type = 'button';
          locate.addEventListener('click', () => {
            revealConversationCall(tool.call_id);
          });
          actions.append(locate);
          detail.append(actions);
        }
        button.addEventListener('click', () => {
          const expanded = button.getAttribute('aria-expanded') === 'true';
          button.setAttribute('aria-expanded', expanded ? 'false' : 'true');
          detail.hidden = expanded;
        });
        item.append(button, detail);
        steps.append(item);
      });
      group.append(steps);
      timeline.append(group);
    });
    container.append(timeline);
  }

  function updateWorkbenchViews() {
    const tools = collectTools();
    const artifacts = collectArtifacts(tools);
    resultsContainers.forEach((container) => renderResultsInto(container, artifacts));
    activityContainers.forEach((container) => renderActivityInto(container));
  }

  /* ---------- project chip, switcher, and Control Center management ---------- */

  const ACTIVE_PROJECT_KEY = 'soma.activeProject.v1';
  const PINNED_PROJECTS_KEY = 'soma.pinnedProjects.v1';

  function readStoredJson(key, fallback) {
    try {
      const raw = window.localStorage ? window.localStorage.getItem(key) : null;
      if (!raw) return fallback;
      return JSON.parse(raw);
    } catch (_) {
      return fallback;
    }
  }

  function writeStoredJson(key, value) {
    try {
      if (window.localStorage) window.localStorage.setItem(key, JSON.stringify(value));
    } catch (_) {
      /* Storage can be unavailable; project state remains usable in memory. */
    }
  }

  function readProjectPreference() {
    try {
      const raw = window.localStorage ? window.localStorage.getItem(ACTIVE_PROJECT_KEY) : null;
      if (raw === null) return { present: false, projectId: null };
      const parsed = JSON.parse(raw);
      if (parsed && parsed.projectId === null) return { present: true, projectId: null };
      if (parsed && typeof parsed.projectId === 'string' && parsed.projectId) {
        return { present: true, projectId: parsed.projectId };
      }
    } catch (_) {
      /* fall through to default selection */
    }
    return { present: false, projectId: null };
  }

  function writeProjectPreference(projectId) {
    writeStoredJson(ACTIVE_PROJECT_KEY, { projectId: projectId || null });
  }

  function loadPinnedProjects() {
    const raw = readStoredJson(PINNED_PROJECTS_KEY, []);
    return Array.isArray(raw)
      ? raw.filter((id) => typeof id === 'string' && id.length > 0)
      : [];
  }

  function persistPinnedProjects() {
    writeStoredJson(PINNED_PROJECTS_KEY, state.pinnedProjects);
  }

  function togglePinnedProject(projectId) {
    const pinned = new Set(state.pinnedProjects);
    if (pinned.has(projectId)) pinned.delete(projectId);
    else pinned.add(projectId);
    state.pinnedProjects = Array.from(pinned);
    persistPinnedProjects();
    if (state.projectSwitcher) renderProjectSwitcher();
    if (shell.state.controlOpen && shell.state.controlSection === 'projects') {
      renderProjectsControl();
    }
  }

  function projectErrorMessage(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    return text('error.generic');
  }

  function activeProject() {
    return (
      state.projects.find((project) => project.project_id === state.activeProjectId) || null
    );
  }

  function updateProjectChip() {
    const chip = $('projectChip');
    const label = $('projectChipLabel');
    if (!chip || !label) return;
    const project = activeProject();
    const projects = state.projectSwitcher?.projects ?? activeProjects(state.projects);
    const name = project ? projectDisplayName(project, projects) : text('ui.project.inbox');
    if (label.textContent !== name) label.textContent = name;
    chip.setAttribute(
      'aria-label',
      formatText('a11y.project_chip', { name }),
    );
    chip.title = text('ui.project.switch');
  }

  function projectMeta(project) {
    if (!project) return '';
    if (Array.isArray(project.aliases) && project.aliases.length) {
      return project.aliases.join(', ');
    }
    return typeof project.summary === 'string' ? project.summary : '';
  }

  function projectSwitcherRow(project, inbox) {
    const row = create('div', 'project-switcher-row');
    row.setAttribute('role', 'listitem');
    const option = create('button', 'project-switcher-option');
    option.type = 'button';
    const isActive = inbox
      ? state.activeProjectId === null
      : state.activeProjectId === project.project_id;
    if (isActive) {
      option.classList.add('is-active');
      option.setAttribute('aria-current', 'true');
    }
    option.append(
      create(
        'span',
        'project-switcher-name',
        inbox ? text('ui.project.inbox') : projectDisplayName(project, state.projectSwitcher.projects),
      ),
    );
    const meta = inbox ? '' : projectMeta(project);
    if (meta) option.append(create('span', 'project-switcher-meta', meta));
    option.addEventListener('click', () => switchProject(inbox ? null : project.project_id));
    row.append(option);
    if (!inbox) {
      const pinned = state.pinnedProjects.includes(project.project_id);
      const pin = create(
        'button',
        'project-pin-btn',
        text(pinned ? 'ui.project.unpin' : 'ui.project.pin'),
      );
      pin.type = 'button';
      pin.setAttribute('aria-pressed', pinned ? 'true' : 'false');
      pin.title = text(pinned ? 'ui.project.unpin' : 'ui.project.pin');
      pin.setAttribute('aria-label', pin.title);
      pin.addEventListener('click', (event) => {
        event.stopPropagation();
        togglePinnedProject(project.project_id);
      });
      row.append(pin);
    }
    return row;
  }

  function renderProjectSwitcher() {
    const list = $('projectSwitcherList');
    if (!list || !state.projectSwitcher) return;
    list.replaceChildren();
    const { projects, query } = state.projectSwitcher;
    const inboxLabel = text('ui.project.inbox');
    const inboxVisible =
      !query.trim() || inboxLabel.toLowerCase().includes(query.trim().toLowerCase());
    if (inboxVisible) {
      list.append(projectSwitcherRow(null, true));
    }
    const { pinned, recent } = orderProjects(projects, state.pinnedProjects, query);
    const addSection = (headingKey, projects) => {
      if (!projects.length) return;
      list.append(create('p', 'project-switcher-section', text(headingKey)));
      projects.forEach((project) => list.append(projectSwitcherRow(project, false)));
    };
    addSection('ui.project.pinned', pinned);
    addSection('ui.project.recent', recent);
    if (!list.children.length) {
      list.append(create('p', 'project-switcher-empty', text('ui.project.empty')));
    }
  }

  function openProjectSwitcher() {
    const panel = $('projectSwitcher');
    const chip = $('projectChip');
    if (!panel || !chip || state.projectSwitcher) return;
    // 异步刷新只更新目录，展开期间保留列表，避免替换按下中的按钮。
    let close;
    const closed = new Promise((resolve) => { close = resolve; });
    state.projectSwitcher = { projects: activeProjects(state.projects), query: '', closed, close };
    panel.hidden = false;
    chip.setAttribute('aria-expanded', 'true');
    const search = $('projectSearchInput');
    if (search) search.value = '';
    renderProjectSwitcher();
  }

  function closeProjectSwitcher(options = {}) {
    const { restoreFocus = true } = options;
    const switcher = state.projectSwitcher;
    if (!switcher) return;
    state.projectSwitcher = null;
    const panel = $('projectSwitcher');
    const chip = $('projectChip');
    if (panel) panel.hidden = true;
    if (chip) {
      chip.setAttribute('aria-expanded', 'false');
      if (restoreFocus) chip.focus({ preventScroll: true });
    }
    updateProjectChip();
    switcher.close();
  }

  function toggleProjectSwitcher() {
    if (state.projectSwitcher) closeProjectSwitcher();
    else openProjectSwitcher();
  }

  function syncStateFromActiveSession() {
    const session = sessionStore.current();
    state.busy = !!session.busy;
    state.cancelRequested = !!session.cancelRequested;
    state.activeStreamId = session.activeStreamId || null;
    state.serverMessages = Array.isArray(session.messages) ? session.messages.slice() : [];
    state.turnMeta =
      session.turnMeta && typeof session.turnMeta === 'object' ? { ...session.turnMeta } : {};
    const composer = $('composerInput');
    if (composer) composer.value = session.draft || '';
  }

  async function activateProject(projectId, selection, { focus = false } = {}) {
    if (selection !== projectSelection) return;
    let session;
    try {
      session = await invoke('project_session', { projectId });
    } catch (error) {
      if (selection === projectSelection) throw error;
      return;
    }
    // 恢复会话会改变工作台宽度。菜单再次展开时，等待关闭并重新核对选择。
    while (state.projectSwitcher && selection === projectSelection) {
      await state.projectSwitcher.closed;
    }
    if (selection !== projectSelection) return;
    const composer = $('composerInput');
    if (composer && sessionTarget().sessionId) sessionStore.setDraft(composer.value);
    const wrap = $('threadWrap');
    if (wrap && sessionTarget().sessionId) sessionStore.setScrollTop(wrap.scrollTop);
    const target = {
      sessionId: session.session_id,
      projectId: session.project_id || null,
    };
    // 当前视图的序号独立于待完成的选择，同一会话再次打开也能拒绝旧结果。
    activeProjectSelection = selection;
    state.activeProjectId = target.projectId;
    writeProjectPreference(target.projectId);
    sessionStore.activate(target);
    state.workingEl = null;
    state.liveProcess = null;
    state.streamEl = null;
    state.streamText = '';
    state.questions = [];
    state.questionDrafts = {};
    state.batchDrafts.clear();
    state.batchErrors.clear();
    state.hiddenQuestions = new Set();
    state.contextCheckpoint = null;
    state.contextError = '';
    state.compactedExpanded = false;
    resetConversation($('thread'));
    $('thread').replaceChildren();
    shell.useSession(target.sessionId);
    syncStateFromActiveSession();
    updateProjectChip();
    updateComposer();
    document.body.classList.remove('has-messages');
    await loadHistory();
    if (!isActiveTarget(target, selection)) return;
    await loadQuestions();
    if (!isActiveTarget(target, selection)) return;
    const threadWrap = $('threadWrap');
    if (threadWrap) threadWrap.scrollTop = sessionStore.scrollTop();
    if (state.busy) appendWorking();
    updateEmptyState();
    updateContextViews();
    updateWorkbenchViews();
    updateComposer();
    if (focus && selection === projectSelection) focusComposer();
  }

  async function switchProject(projectId) {
    const selection = ++projectSelection;
    closeProjectSwitcher({ restoreFocus: false });
    try {
      await activateProject(projectId, selection, { focus: true });
    } catch (error) {
      if (selection === projectSelection) showWorkspaceToast(projectErrorMessage(error));
    }
  }

  async function loadProjectOverview() {
    const request = ++projectOverviewRequest;
    try {
      const overview = await invoke('projects_overview');
      if (request !== projectOverviewRequest) return;
      state.projects = Array.isArray(overview && overview.projects) ? overview.projects : [];
      state.defaultProjectId =
        overview && typeof overview.default_project_id === 'string'
          ? overview.default_project_id
          : null;
    } catch (_) {
      /* keep previous overview when the host is temporarily unavailable */
      return;
    }
    state.pinnedProjects = state.pinnedProjects.filter((id) =>
      state.projects.some((project) => project.project_id === id),
    );
    if (!state.projectSwitcher) updateProjectChip();
    if (shell.state.controlOpen && shell.state.controlSection === 'projects') {
      renderProjectsControl();
    }
  }

  async function createProjectAndSwitch() {
    const selection = ++projectSelection;
    closeProjectSwitcher({ restoreFocus: false });
    showProjectsError('');
    showProjectsStatus('');
    try {
      const created = await invoke('create_project', {
        name: text('ui.project.new_name'),
        summary: null,
        aliases: [],
      });
      // 先使用创建结果，目录刷新与会话切换并行，避免旧目录覆盖新项目。
      state.projects = [...state.projects.filter((project) => project.project_id !== created.project_id), created];
      void loadProjectOverview();
      await activateProject(created.project_id, selection, { focus: true });
      showWorkspaceToast(text('ui.project.created'));
      if (shell.state.controlOpen && shell.state.controlSection === 'projects') {
        renderProjectsControl();
        showProjectsStatus(text('ui.project.created'));
      }
      return created;
    } catch (error) {
      const message = projectErrorMessage(error);
      showWorkspaceToast(message);
      if (shell.state.controlOpen && shell.state.controlSection === 'projects') {
        showProjectsError(message);
      }
      return null;
    }
  }

  function showProjectsStatus(message) {
    const node = $('projectsStatus');
    if (!node) return;
    node.hidden = !message;
    node.textContent = message || '';
  }

  function showProjectsError(message) {
    const node = $('projectsError');
    if (!node) return;
    node.hidden = !message;
    node.textContent = message || '';
  }

  async function fallbackProjectAfterRemoval(removedProjectId, selection) {
    if (selection !== projectSelection || state.activeProjectId !== removedProjectId) return;
    const fallback = resolveInitialProjectId(
      { present: false, projectId: null },
      state.projects.filter((project) => project.project_id !== removedProjectId),
    );
    await activateProject(fallback, ++projectSelection);
  }

  async function saveProjectCard(project, fields, overrides = {}) {
    const name = fields.nameInput.value.trim();
    if (!name) {
      fields.error.hidden = false;
      fields.error.textContent = text('error.invalid_input');
      return null;
    }
    const status = overrides.status || project.status;
    const selection = projectSelection;
    try {
      const updated = await invoke('update_project', {
        projectId: project.project_id,
        name,
        summary: fields.summaryInput.value.trim(),
        aliases: parseAliases(fields.aliasesInput.value),
        status,
      });
      await loadProjectOverview();
      if (status === 'archived') {
        await fallbackProjectAfterRemoval(project.project_id, selection);
      }
      renderProjectsControl();
      showProjectsStatus(
        text(overrides.statusMessage || (status === 'archived' ? 'ui.project.archived' : 'ui.project.saved')),
      );
      return updated;
    } catch (error) {
      fields.error.hidden = false;
      fields.error.textContent = projectErrorMessage(error);
      return null;
    }
  }

  async function deleteProjectFromControl(project) {
    const confirmed = window.confirm(text('ui.project.confirm_delete'));
    if (!confirmed) return;
    showProjectsError('');
    showProjectsStatus('');
    const selection = projectSelection;
    try {
      await invoke('delete_project', { projectId: project.project_id });
      await loadProjectOverview();
      await fallbackProjectAfterRemoval(project.project_id, selection);
      renderProjectsControl();
      showProjectsStatus(text('ui.project.deleted'));
    } catch (error) {
      showProjectsError(projectErrorMessage(error));
    }
  }

  async function duplicateProjectFromControl(project) {
    showProjectsError('');
    showProjectsStatus('');
    try {
      await invoke('duplicate_project', { projectId: project.project_id });
      await loadProjectOverview();
      renderProjectsControl();
      showProjectsStatus(text('ui.project.duplicated'));
    } catch (error) {
      showProjectsError(projectErrorMessage(error));
    }
  }

  async function mergeProjectFromControl(project, select) {
    const targetId = select.value;
    const target = state.projects.find((item) => item.project_id === targetId);
    if (!target) return;
    const confirmed = window.confirm(
      formatText('ui.project.confirm_merge', {
        source: project.name,
        target: target.name,
      }),
    );
    if (!confirmed) return;
    showProjectsError('');
    showProjectsStatus('');
    const selection = projectSelection;
    try {
      await invoke('merge_projects', {
        sourceId: project.project_id,
        targetId,
      });
      await loadProjectOverview();
      if (selection === projectSelection && state.activeProjectId === project.project_id) {
        await activateProject(targetId, ++projectSelection);
      }
      renderProjectsControl();
      showProjectsStatus(text('ui.project.merged'));
    } catch (error) {
      showProjectsError(projectErrorMessage(error));
    }
  }

  function renderProjectControlCard(project) {
    const card = create('article', 'project-control-card');
    if (project.status === 'archived') card.classList.add('archived');
    const head = create('div', 'project-control-head');
    head.append(create('strong', '', project.name));
    if (project.is_default) {
      head.append(create('span', 'project-badge', text('ui.project.default')));
    }
    if (project.status === 'archived') {
      head.append(create('span', 'project-badge archived', text('ui.project.archived')));
    }
    card.append(head);
    const fields = create('div', 'project-control-fields');
    const nameLabel = create('label', '');
    nameLabel.append(create('span', '', text('ui.project.name')));
    const nameInput = create('input');
    nameInput.type = 'text';
    nameInput.value = project.name;
    nameInput.placeholder = text('ui.project.name_placeholder');
    nameInput.setAttribute('aria-label', text('ui.project.name'));
    nameLabel.append(nameInput);
    const aliasesLabel = create('label', '');
    aliasesLabel.append(create('span', '', text('ui.project.aliases')));
    const aliasesInput = create('input');
    aliasesInput.type = 'text';
    aliasesInput.value = (project.aliases || []).join(', ');
    aliasesInput.placeholder = text('ui.project.aliases_placeholder');
    aliasesInput.setAttribute('aria-label', text('ui.project.aliases'));
    aliasesLabel.append(aliasesInput);
    const summaryLabel = create('label', 'wide');
    summaryLabel.append(create('span', '', text('ui.project.summary')));
    const summaryInput = create('input');
    summaryInput.type = 'text';
    summaryInput.value = project.summary || '';
    summaryInput.placeholder = text('ui.project.summary_placeholder');
    summaryInput.setAttribute('aria-label', text('ui.project.summary'));
    summaryLabel.append(summaryInput);
    fields.append(nameLabel, aliasesLabel, summaryLabel);
    card.append(fields);
    const error = create('p', 'project-control-error');
    error.hidden = true;
    card.append(error);
    const actions = create('div', 'project-control-actions');
    const fieldRefs = { nameInput, aliasesInput, summaryInput, error };

    const save = create('button', '', text('ui.project.save'));
    save.type = 'button';
    save.addEventListener('click', () => saveProjectCard(project, fieldRefs));
    actions.append(save);

    const toggleArchive = create(
      'button',
      '',
      text(project.status === 'archived' ? 'ui.project.restore' : 'ui.project.archive'),
    );
    toggleArchive.type = 'button';
    toggleArchive.addEventListener('click', () =>
      saveProjectCard(project, fieldRefs, {
        status: project.status === 'archived' ? 'active' : 'archived',
        statusMessage:
          project.status === 'archived' ? 'ui.project.saved' : 'ui.project.archived',
      }),
    );
    actions.append(toggleArchive);

    const duplicate = create('button', '', text('ui.project.duplicate'));
    duplicate.type = 'button';
    duplicate.addEventListener('click', () => duplicateProjectFromControl(project));
    actions.append(duplicate);

    const pinned = state.pinnedProjects.includes(project.project_id);
    const pin = create('button', '', text(pinned ? 'ui.project.unpin' : 'ui.project.pin'));
    pin.type = 'button';
    pin.setAttribute('aria-pressed', pinned ? 'true' : 'false');
    pin.addEventListener('click', () => togglePinnedProject(project.project_id));
    actions.append(pin);

    const targets = mergeTargets(state.projects, project.project_id);
    if (!project.is_default && project.status !== 'archived' && targets.length) {
      const select = create('select');
      select.setAttribute(
        'aria-label',
        formatText('ui.project.merge_into', { name: project.name }),
      );
      targets.forEach((target) => {
        const option = create('option', '', target.name);
        option.value = target.project_id;
        select.append(option);
      });
      const merge = create('button', '', text('ui.project.merge'));
      merge.type = 'button';
      merge.addEventListener('click', () => mergeProjectFromControl(project, select));
      actions.append(select, merge);
    }

    const remove = create('button', 'danger', text('ui.project.delete'));
    remove.type = 'button';
    remove.addEventListener('click', () => deleteProjectFromControl(project));
    actions.append(remove);
    card.append(actions);
    return card;
  }

  function renderProjectsControl() {
    const list = $('projectsControlList');
    if (!list) return;
    list.replaceChildren();
    const sorted = [...state.projects].sort(
      (left, right) =>
        String(right.updated_at || '').localeCompare(String(left.updated_at || '')) ||
        String(left.name || '').localeCompare(String(right.name || '')),
    );
    if (!sorted.length) {
      list.append(create('p', 'project-switcher-empty', text('ui.project.empty')));
      return;
    }
    sorted.forEach((project) => list.append(renderProjectControlCard(project)));
  }

  /* ---------- context checkpoint and compacted-history boundary ---------- */

  function contextErrorText(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    return text('error.generic');
  }

  async function refreshContextCheckpoint() {
    const target = sessionTarget();
    const selection = activeProjectSelection;
    try {
      const checkpoint = await invoke('context_checkpoint', targetArgs(target));
      if (!isActiveTarget(target, selection)) return;
      state.contextCheckpoint = checkpoint && typeof checkpoint === 'object' ? checkpoint : null;
      state.contextError = '';
    } catch (error) {
      if (!isActiveTarget(target, selection)) return;
      if (error && error.code === 'context_not_found') {
        state.contextCheckpoint = null;
        state.contextError = '';
      } else {
        state.contextCheckpoint = null;
        state.contextError = contextErrorText(error);
      }
    }
    updateContextViews();
  }

  function updateContextViews() {
    contextContainers.forEach((container) => renderContextInto(container));
    guideRefreshers.forEach((refresh) => refresh());
    syncCompactionBoundary();
  }

  function ensureCompactionBoundary(thread) {
    let boundary = thread.querySelector('.compaction-boundary');
    if (boundary) return boundary;
    boundary = create('div', 'compaction-boundary');
    const toggle = create('button', 'compaction-toggle');
    toggle.type = 'button';
    toggle.setAttribute('aria-controls', 'thread');
    const icon = create('span', 'compaction-toggle-icon');
    icon.setAttribute('aria-hidden', 'true');
    setIcon(icon, 'chevronDown');
    toggle.append(icon, create('span', 'compaction-toggle-label'));
    toggle.addEventListener('click', () => {
      state.compactedExpanded = !state.compactedExpanded;
      syncCompactionBoundary();
    });
    const open = create('button', 'compaction-open');
    open.type = 'button';
    open.textContent = text('ui.context.boundary_open');
    open.title = text('ui.context.boundary_open');
    open.addEventListener('click', () => {
      openResource('soma-resource://context');
    });
    boundary.append(toggle, open);
    return boundary;
  }

  function syncCompactionBoundary() {
    const thread = $('thread');
    if (!thread) return;
    const checkpoint = state.contextCheckpoint;
    const cutoff =
      checkpoint && Number.isFinite(Number(checkpoint.shadowed_to_message_id))
        ? Number(checkpoint.shadowed_to_message_id)
        : null;
    const rows = Array.from(thread.querySelectorAll('.msg[data-message-id]'));
    const shadowed = [];
    rows.forEach((row) => {
      const isShadowed = cutoff !== null && Number(row.dataset.messageId) <= cutoff;
      if (isShadowed) shadowed.push(row);
      row.hidden = isShadowed && !state.compactedExpanded;
    });
    Array.from(thread.querySelectorAll('.conversation-turn')).forEach((turn) => {
      const turnRows = Array.from(turn.querySelectorAll('.msg[data-message-id]'));
      if (!turnRows.length) return;
      const allShadowed =
        cutoff !== null &&
        turnRows.every((row) => Number(row.dataset.messageId) <= cutoff);
      turn.hidden = allShadowed && !state.compactedExpanded;
    });
    const boundary = thread.querySelector('.compaction-boundary');
    if (cutoff === null || !shadowed.length) {
      if (boundary) boundary.remove();
      return;
    }
    const node = ensureCompactionBoundary(thread);
    node.dataset.expanded = state.compactedExpanded ? 'true' : 'false';
    const toggle = node.querySelector('.compaction-toggle');
    const label = formatText('ui.context.boundary', { count: String(shadowed.length) });
    toggle.querySelector('.compaction-toggle-label').textContent = label;
    const toggleTitle = text(
      state.compactedExpanded ? 'ui.context.boundary_hide' : 'ui.context.boundary_show',
    );
    toggle.title = toggleTitle;
    toggle.setAttribute('aria-label', toggleTitle);
    toggle.setAttribute('aria-expanded', state.compactedExpanded ? 'true' : 'false');
    const lastShadowed = shadowed[shadowed.length - 1];
    const lastTurn = lastShadowed.closest('.conversation-turn');
    let anchor = lastShadowed;
    if (lastTurn) {
      const turnRows = Array.from(lastTurn.querySelectorAll('.msg[data-message-id]'));
      if (
        turnRows.length &&
        turnRows.every((row) => Number(row.dataset.messageId) <= cutoff)
      ) {
        anchor = lastTurn;
      }
    }
    if (anchor.nextElementSibling !== node) anchor.after(node);
  }

  function renderContextInto(container) {
    container.replaceChildren();
    container.append(
      workbenchIntro('ui.context.eyebrow', 'ui.context.title', 'ui.context.subtitle'),
    );
    const checkpoint = state.contextCheckpoint;
    if (!checkpoint) {
      const empty = create(
        'p',
        `files-note context-empty${state.contextError ? ' files-error-note' : ''}`,
        state.contextError || text('ui.context.empty'),
      );
      container.append(empty);
      return;
    }
    const meta = create('dl', 'context-meta');
    const addMeta = (labelKey, value, mono = false) => {
      meta.append(
        create('dt', '', text(labelKey)),
        create('dd', mono ? 'context-meta-mono' : '', value),
      );
    };
    addMeta('ui.context.model', checkpoint.model || text('ui.context.not_reported'));
    addMeta(
      'ui.context.prompt_version',
      typeof checkpoint.prompt_version === 'number'
        ? formatText('ui.context.prompt_version_value', {
            version: String(checkpoint.prompt_version),
          })
        : text('ui.context.not_reported'),
    );
    addMeta(
      'ui.context.shadowed_range',
      formatText('ui.context.shadowed_range_value', {
        from: String(checkpoint.shadowed_from_message_id ?? '—'),
        to: String(checkpoint.shadowed_to_message_id ?? '—'),
      }),
    );
    addMeta(
      'ui.context.input_tokens',
      typeof checkpoint.input_tokens === 'number'
        ? String(checkpoint.input_tokens)
        : text('ui.context.not_reported'),
    );
    addMeta(
      'ui.context.output_tokens',
      typeof checkpoint.output_tokens === 'number'
        ? String(checkpoint.output_tokens)
        : text('ui.context.not_reported'),
    );
    if (checkpoint.created_at) {
      addMeta('ui.context.created_at', formatMemoryTime(checkpoint.created_at));
    }
    if (checkpoint.checkpoint_id) {
      addMeta('ui.context.checkpoint_id', checkpoint.checkpoint_id, true);
    }
    container.append(meta);
    const summary = create('section', 'context-summary');
    summary.append(create('h3', 'context-summary-title', text('ui.context.summary')));
    if (checkpoint.summary_truncated) {
      summary.append(
        create('p', 'context-summary-note', text('ui.context.summary_truncated')),
      );
    }
    summary.append(
      create(
        'div',
        'context-summary-text',
        typeof checkpoint.summary === 'string' ? checkpoint.summary : '',
      ),
    );
    container.append(summary);
  }

  /* ---------- Workbench tab content and workspace folder ---------- */

  function shortWorkspacePath(path) {
    const value = String(path || '');
    const match = /^\/Users\/[^/]+(\/.*)?$/.exec(value);
    if (match) return `~${match[1] || ''}` || '~';
    return value;
  }

  function updateWorkspaceChip() {
    const label = $('workspaceChipLabel');
    if (label) {
      label.textContent = shortWorkspacePath(state.workspaceRoot) || text('ui.workspace.label');
    }
    const chip = $('workspaceChip');
    if (chip) chip.title = state.workspaceRoot || text('ui.workspace.change');
    const note = $('workspaceSettingNote');
    if (note) note.textContent = shortWorkspacePath(state.workspaceRoot) || text('ui.workspace.label');
  }

  function showWorkspaceToast(message) {
    const node = $('workspaceToast');
    if (!node) return;
    if (!message) {
      node.hidden = true;
      node.textContent = '';
      return;
    }
    node.hidden = false;
    node.textContent = message;
    clearTimeout(workspaceToastTimer);
    workspaceToastTimer = setTimeout(() => {
      node.hidden = true;
      node.textContent = '';
    }, 4200);
  }

  function workspaceErrorText(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    if (error && typeof error.code === 'string') return error.code;
    return text('error.generic');
  }

  // 原生文件夹选择由 Rust 端执行；取消返回 null，不改变当前工作区。
  async function chooseWorkspaceFolder() {
    if (state.busy || state.workspaceChanging) return;
    state.workspaceChanging = true;
    try {
      const picked = await invoke('choose_workspace_folder');
      if (typeof picked !== 'string' || !picked) return;
      const bootstrap = await invoke('set_workspace_root', { path: picked });
      applyWorkspaceChange(bootstrap);
      showWorkspaceToast(text('ui.workspace.changed'));
    } catch (error) {
      showWorkspaceToast(workspaceErrorText(error));
    } finally {
      state.workspaceChanging = false;
    }
  }

  // 工作区切换返回新的 bootstrap；仅更新元数据并刷新文件页，不重置对话 DOM。
  function applyWorkspaceChange(bootstrap) {
    if (!bootstrap || typeof bootstrap !== 'object') return;
    if (typeof bootstrap.workspace_root === 'string') state.workspaceRoot = bootstrap.workspace_root;
    if (bootstrap.provider) state.provider = bootstrap.provider;
    if (bootstrap.permission_mode) state.permissionMode = bootstrap.permission_mode;
    if (bootstrap.messages) state.messages = bootstrap.messages;
    if (bootstrap.locale) state.locale = bootstrap.locale;
    applyStaticCopy();
    renderPermissionMode();
    updateWorkspaceChip();
    if ($('modelEndpoint')) populateModelForm();
    renderProvider();
    shell.closeAllPreviewTabs();
    filesControllers.forEach((refresh) => refresh());
  }

  function createWorkbenchTab(tab) {
    if (tab.kind === 'guide') return createGuideTab(tab);
    if (tab.kind === 'files') return createFilesTab(tab);
    if (tab.kind === 'results') return createResultsTab(tab);
    if (tab.kind === 'activity') return createActivityTab(tab);
    if (tab.kind === 'context') return createContextTab(tab);
    if (tab.kind === 'terminal') return createTerminalTab(tab);
    if (tab.kind === 'preview') return createPreviewTab(tab);
    return { element: create('div', 'wb-empty', text('error.generic')) };
  }

  function createGuideTab(tab) {
    const page = create('div', 'guide-page');
    const hero = create('img', 'guide-hero');
    hero.src = 'logo.png';
    hero.alt = '';
    hero.setAttribute('aria-hidden', 'true');
    const entries = create('div', 'guide-entries');
    page.append(hero, entries);
    const render = () => {
      const defs = [
        {
          kind: 'files',
          icon: 'folderClosed',
          iconClass: 'kind-files',
          titleKey: 'ui.workbench.guide_files_title',
          bodyKey: 'ui.workbench.guide_files_body',
        },
        {
          kind: 'results',
          icon: 'check',
          iconClass: 'kind-results',
          titleKey: 'ui.workbench.guide_results_title',
          bodyKey: 'ui.workbench.guide_results_body',
        },
        {
          kind: 'activity',
          icon: 'clock',
          iconClass: 'kind-activity',
          titleKey: 'ui.workbench.guide_activity_title',
          bodyKey: 'ui.workbench.guide_activity_body',
        },
      ];
      const terminalDisabled = state.permissionMode === 'read_only';
      defs.push({
        kind: 'terminal',
        icon: 'terminal',
        iconClass: 'kind-terminal',
        titleKey: 'ui.terminal.guide_title',
        bodyKey: terminalDisabled ? 'ui.terminal.guide_read_only' : 'ui.terminal.guide_body',
        disabled: terminalDisabled,
      });
      if (state.contextCheckpoint) {
        defs.push({
          kind: 'context',
          icon: 'file',
          iconClass: 'kind-context',
          titleKey: 'ui.context.guide_title',
          bodyKey: 'ui.context.guide_body',
        });
      }
      entries.replaceChildren();
      defs.forEach((def) => {
        const button = create('button', 'guide-entry');
        button.type = 'button';
        button.dataset.guideEntry = def.kind;
        button.disabled = !!def.disabled;
        if (def.disabled) {
          button.classList.add('is-disabled');
          button.title = text('ui.terminal.guide_read_only');
        }
        const icon = create('span', `guide-entry-icon ${def.iconClass}`);
        setIcon(icon, def.icon);
        const copy = create('span', 'guide-entry-text');
        copy.append(
          create('span', 'guide-entry-title', text(def.titleKey)),
          create('span', 'guide-entry-desc', text(def.bodyKey)),
        );
        button.append(icon, copy);
        button.addEventListener('click', () => {
          if (def.disabled) return;
          if (def.kind === 'terminal') {
            openTerminalFromGuide(tab.id);
            return;
          }
          shell.replaceTabWithPage(tab.id, def.kind);
        });
        entries.append(button);
      });
    };
    guideRefreshers.add(render);
    render();
    return {
      element: page,
      onShow: render,
      onClose() {
        guideRefreshers.delete(render);
      },
    };
  }

  function createFilesTab(tab) {
    const page = create('div', 'files-page');
    const header = create('header', 'files-header');
    const pathButton = create('button', 'files-path');
    pathButton.type = 'button';
    const pathIcon = create('span', 'files-path-icon');
    setIcon(pathIcon, 'folderClosed');
    const pathText = create('span', 'files-path-text');
    pathButton.append(pathIcon, pathText);
    pathButton.addEventListener('click', chooseWorkspaceFolder);
    const fill = create('span', 'files-header-fill');
    const reload = create('button', 'icon-btn files-tool');
    reload.type = 'button';
    reload.title = text('ui.workbench.files_refresh');
    reload.setAttribute('aria-label', reload.title);
    setIcon(reload, 'refresh');
    const change = create('button', 'icon-btn files-tool');
    change.type = 'button';
    change.title = text('ui.workspace.change');
    change.setAttribute('aria-label', change.title);
    setIcon(change, 'folderChange');
    change.addEventListener('click', chooseWorkspaceFolder);
    header.append(pathButton, fill, reload, change);
    const error = create('p', 'memory-error files-error');
    error.hidden = true;
    error.setAttribute('role', 'alert');
    const tree = create('div', 'files-tree');
    tree.setAttribute('role', 'tree');
    page.append(header, error, tree);

    let loaded = false;
    let loading = false;
    let loadedRoot = state.workspaceRoot;
    let requestToken = 0;

    const updateRoot = () => {
      pathText.textContent = shortWorkspacePath(state.workspaceRoot) || text('ui.workspace.label');
      pathButton.title = state.workspaceRoot || text('ui.workspace.change');
    };
    const showError = (message) => {
      error.hidden = !message;
      error.textContent = message || '';
    };
    const load = async (force) => {
      if (loading && !force) return;
      if (loaded && !force && loadedRoot === state.workspaceRoot) return;
      const token = ++requestToken;
      loading = true;
      showError('');
      if (!loaded) {
        tree.replaceChildren(create('p', 'files-note', text('ui.workbench.files_loading')));
      }
      try {
        const entries = await invoke('workspace_list', { path: null, ...sessionArgs() });
        if (token !== requestToken) return;
        loaded = true;
        loadedRoot = state.workspaceRoot;
        tree.replaceChildren();
        if (!Array.isArray(entries) || entries.length === 0) {
          tree.append(create('p', 'files-note', text('ui.workbench.files_empty')));
          return;
        }
        renderWorkspaceEntries(entries, tree, tab.id);
      } catch (err) {
        if (token !== requestToken) return;
        loaded = false;
        tree.replaceChildren();
        showError(workspaceErrorText(err));
      } finally {
        if (token === requestToken) loading = false;
      }
    };
    reload.addEventListener('click', () => {
      loaded = false;
      load(true);
    });
    const refresh = () => {
      updateRoot();
      loaded = false;
      load(true);
    };
    filesControllers.add(refresh);
    return {
      element: page,
      onShow() {
        updateRoot();
        load(false);
      },
      onClose() {
        filesControllers.delete(refresh);
      },
    };
  }

  function renderWorkspaceEntries(entries, container, filesTabId) {
    entries.forEach((entry) => {
      const row = create('div', 'files-row');
      row.setAttribute('role', 'treeitem');
      if (entry.is_dir) {
        row.setAttribute('aria-expanded', 'false');
        const button = create('button', 'files-entry is-dir');
        button.type = 'button';
        button.setAttribute('aria-expanded', 'false');
        const icon = create('span', 'files-entry-icon is-dir');
        setIcon(icon, 'folderClosed');
        const name = create('span', 'files-entry-name', entry.name || entry.path || '');
        button.append(icon, name);
        const children = create('div', 'files-children');
        children.hidden = true;
        children.setAttribute('role', 'group');
        let nestedLoaded = false;
        let nestedLoading = false;
        button.addEventListener('click', async () => {
          const expanded = button.getAttribute('aria-expanded') === 'true';
          const next = !expanded;
          button.setAttribute('aria-expanded', next ? 'true' : 'false');
          row.setAttribute('aria-expanded', next ? 'true' : 'false');
          setIcon(icon, next ? 'folderOpen' : 'folderClosed');
          children.hidden = !next;
          if (!next || nestedLoaded || nestedLoading) return;
          nestedLoading = true;
          children.replaceChildren(create('p', 'files-note', text('ui.workbench.files_loading')));
          try {
            const nested = await invoke('workspace_list', { path: entry.path, ...sessionArgs() });
            nestedLoaded = true;
            children.replaceChildren();
            if (!Array.isArray(nested) || nested.length === 0) {
              children.append(create('p', 'files-note', text('ui.workbench.files_empty')));
            } else {
              renderWorkspaceEntries(nested, children, filesTabId);
            }
          } catch (err) {
            children.replaceChildren(
              create('p', 'files-note files-error-note', workspaceErrorText(err)),
            );
          } finally {
            nestedLoading = false;
          }
        });
        row.append(button, children);
      } else {
        const button = create('button', 'files-entry is-file');
        button.type = 'button';
        const icon = create('span', 'files-entry-icon is-file');
        setIcon(icon, 'file');
        const name = create('span', 'files-entry-name', entry.name || entry.path || '');
        button.append(icon, name);
        button.addEventListener('click', () => {
          if (fileOpenMode(entry.path) === 'native') openWorkspaceFileNatively(entry.path);
          else shell.openFile(entry.path, filesTabId);
        });
        row.append(button);
      }
      container.append(row);
    });
  }

  function createResultsTab() {
    const page = create('div', 'results-page');
    page.setAttribute('aria-label', text('a11y.results'));
    const body = create('div', 'drawer-body results-body');
    page.append(body);
    resultsContainers.add(body);
    const render = () => renderResultsInto(body, collectArtifacts(collectTools()));
    render();
    return {
      element: page,
      onShow: render,
      onClose() {
        resultsContainers.delete(body);
      },
    };
  }

  function createActivityTab() {
    const page = create('div', 'activity-page');
    const body = create('div', 'activity-list');
    page.append(body);
    activityContainers.add(body);
    const render = () => renderActivityInto(body);
    render();
    return {
      element: page,
      onShow: render,
      onClose() {
        activityContainers.delete(body);
      },
    };
  }

  function createContextTab() {
    const page = create('div', 'context-page');
    const body = create('div', 'drawer-body context-body');
    page.append(body);
    contextContainers.add(body);
    const render = () => renderContextInto(body);
    render();
    return {
      element: page,
      onShow: render,
      onClose() {
        contextContainers.delete(body);
      },
    };
  }

  function nextTerminalTitle() {
    const used = new Set(
      Object.values(shell.state.dock.tabs)
        .filter((tab) => tab.kind === 'terminal')
        .map((tab) => tab.title),
    );
    let index = 1;
    while (used.has(formatText('ui.terminal.tab_title', { index: String(index) }))) {
      index += 1;
    }
    return formatText('ui.terminal.tab_title', { index: String(index) });
  }

  async function openTerminalFromGuide(guideTabId) {
    if (state.permissionMode === 'read_only') return;
    try {
      const opened = await invoke('terminal_open', { cols: 80, rows: 24, ...sessionArgs() });
      if (!opened || typeof opened.terminal_id !== 'string') return;
      shell.openTerminal(opened.terminal_id, nextTerminalTitle(), guideTabId);
    } catch (error) {
      showWorkspaceToast(workspaceErrorText(error));
    }
  }

  function createTerminalTab(tab) {
    const page = create('div', 'terminal-page');
    page.dataset.status = 'running';
    const header = create('header', 'terminal-header');
    const icon = create('span', 'terminal-icon');
    setIcon(icon, 'terminal');
    const heading = create('div', 'terminal-heading');
    heading.append(
      create('h2', 'terminal-title', tab.title || text('ui.terminal.title')),
      create('p', 'terminal-meta', shortWorkspacePath(state.workspaceRoot) || text('ui.workspace.label')),
    );
    const status = create('span', 'terminal-status', text('ui.terminal.status_running'));
    status.setAttribute('role', 'status');
    const interrupt = create('button', 'terminal-interrupt', text('ui.terminal.interrupt'));
    interrupt.type = 'button';
    header.append(icon, heading, status, interrupt);
    const error = create('p', 'memory-error terminal-error');
    error.hidden = true;
    error.setAttribute('role', 'alert');
    const note = create('p', 'files-note terminal-note');
    note.hidden = true;
    const viewport = create('div', 'terminal-viewport');
    viewport.setAttribute('aria-label', text('a11y.terminal_output'));
    page.append(header, error, note, viewport);

    const terminalId = tab.terminalId;
    const TerminalCtor = window.Terminal;
    const FitAddonCtor = window.FitAddon && window.FitAddon.FitAddon;
    if (typeof TerminalCtor !== 'function') {
      const message = text('error.terminal_unavailable');
      error.hidden = false;
      error.textContent = message;
      note.hidden = false;
      note.textContent = text('ui.terminal.closed_note');
      page.dataset.status = 'closed';
      status.textContent = text('ui.terminal.status_closed');
      return { element: page };
    }
    const terminal = new TerminalCtor({
      convertEol: false,
      cursorBlink: true,
      disableStdin: false,
      fontSize: 12,
      lineHeight: 1.35,
      scrollback: 1000,
      fontFamily: 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace',
      theme: {
        background: '#fbfbfc',
        foreground: '#23262e',
        cursor: '#23262e',
        cursorAccent: '#fbfbfc',
        selectionBackground: '#dbeafe',
        black: '#23262e',
        red: '#c0362c',
        green: '#4f8a5b',
        yellow: '#a56a12',
        blue: '#2f6feb',
        magenta: '#8b5cf6',
        cyan: '#0e7490',
        white: '#e3d5c1',
        brightBlack: '#7a807f',
        brightRed: '#e5534b',
        brightGreen: '#6aa84f',
        brightYellow: '#d4a72c',
        brightBlue: '#4c8dff',
        brightMagenta: '#a78bfa',
        brightCyan: '#22a6b3',
        brightWhite: '#ffffff',
      },
    });
    const fitAddon = FitAddonCtor ? new FitAddonCtor() : null;
    if (fitAddon) terminal.loadAddon(fitAddon);
    terminal.open(viewport);
    const inputProxy = viewport.querySelector('textarea');
    if (inputProxy) inputProxy.setAttribute('aria-label', text('ui.terminal.input_label'));

    let cursor = 0;
    let finished = false;
    let disposed = false;
    let polling = false;
    let timer = null;
    let observer = null;
    let resizeTimer = null;
    let inputQueue = Promise.resolve();
    let lastCols = 0;
    let lastRows = 0;

    const setRunningUi = (running) => {
      interrupt.disabled = !running;
      terminal.options.disableStdin = !running;
      if (inputProxy) inputProxy.disabled = !running;
    };
    const showNote = (message) => {
      note.hidden = false;
      note.textContent = message;
    };
    const showError = (message) => {
      error.hidden = !message;
      error.textContent = message || '';
    };
    const stopTimer = () => {
      if (timer) {
        clearInterval(timer);
        timer = null;
      }
    };
    const markExited = (snapshot) => {
      finished = true;
      setRunningUi(false);
      page.dataset.status = 'exited';
      status.textContent = text('ui.terminal.status_exited');
      let detail = text('ui.terminal.closed_note');
      if (typeof snapshot.exit_code === 'number') {
        detail = `${formatText('ui.terminal.exit_code', { code: String(snapshot.exit_code) })} · ${detail}`;
      } else if (typeof snapshot.signal === 'number') {
        detail = `${formatText('ui.terminal.signal', { signal: String(snapshot.signal) })} · ${detail}`;
      }
      showNote(detail);
    };
    const markClosed = (reason) => {
      finished = true;
      setRunningUi(false);
      page.dataset.status = 'closed';
      status.textContent = text('ui.terminal.status_closed');
      showNote(workspaceErrorText(reason));
    };
    const applySnapshot = (snapshot) => {
      if (!snapshot || typeof snapshot !== 'object') return;
      if (snapshot.truncated) showNote(text('ui.terminal.truncated'));
      if (typeof snapshot.data === 'string' && snapshot.data) terminal.write(snapshot.data);
      if (Number.isFinite(Number(snapshot.next_cursor))) cursor = Number(snapshot.next_cursor);
      if (snapshot.status === 'exited' && !finished) markExited(snapshot);
    };
    const poll = async () => {
      if (disposed || polling || finished) return;
      polling = true;
      try {
        let snapshot;
        do {
          snapshot = await invoke('terminal_read', { terminalId, cursor, ...sessionArgs() });
          if (disposed) return;
          applySnapshot(snapshot);
          if (!snapshot || typeof snapshot !== 'object') break;
        } while (snapshot.has_more && !finished && !disposed);
        if (finished) stopTimer();
        showError('');
      } catch (err) {
        if (!disposed) {
          markClosed(err);
          stopTimer();
        }
      } finally {
        polling = false;
      }
    };
    const splitInput = (data) => {
      const encoder = new TextEncoder();
      const chunks = [];
      let current = '';
      let bytes = 0;
      for (const character of data) {
        const size = encoder.encode(character).length;
        if (bytes + size > 4096 && current) {
          chunks.push(current);
          current = '';
          bytes = 0;
        }
        current += character;
        bytes += size;
      }
      if (current) chunks.push(current);
      return chunks;
    };
    const enqueueInput = (data) => {
      if (finished || disposed || !data) return;
      inputQueue = inputQueue.then(async () => {
        if (finished || disposed) return;
        try {
          for (const chunk of splitInput(data)) {
            await invoke('terminal_input', { terminalId, data: chunk, ...sessionArgs() });
          }
          showError('');
          await poll();
        } catch (err) {
          if (err && (err.code === 'terminal_closed' || err.code === 'terminal_not_found')) {
            markClosed(err);
            stopTimer();
          } else {
            showError(workspaceErrorText(err));
          }
        }
      });
    };
    const fit = () => {
      if (disposed || finished || !fitAddon) return;
      try {
        fitAddon.fit();
      } catch (_) {
        /* The viewport can be zero-sized while a tab is detached. */
      }
    };
    const resize = () => {
      if (disposed || finished) return;
      fit();
      const cols = Math.min(500, Math.max(20, terminal.cols || 0));
      const rows = Math.min(200, Math.max(4, terminal.rows || 0));
      if (cols === lastCols && rows === lastRows) return;
      lastCols = cols;
      lastRows = rows;
      invoke('terminal_resize', { terminalId, cols, rows, ...sessionArgs() }).catch(() => {});
    };
    const scheduleFit = () => {
      if (disposed) return;
      if (resizeTimer) clearTimeout(resizeTimer);
      resizeTimer = setTimeout(() => {
        resizeTimer = null;
        resize();
      }, 0);
    };

    terminal.onData((data) => enqueueInput(data));
    terminal.onResize(() => scheduleFit());
    interrupt.addEventListener('click', () => {
      enqueueInput('\u0003');
      terminal.focus();
    });
    viewport.addEventListener('click', () => terminal.focus());
    if (typeof ResizeObserver === 'function') {
      observer = new ResizeObserver(() => scheduleFit());
      observer.observe(viewport);
    }
    setRunningUi(true);

    return {
      element: page,
      onShow() {
        if (!disposed && !finished) {
          poll();
          if (!timer) timer = setInterval(poll, 120);
          if (typeof requestAnimationFrame === 'function') requestAnimationFrame(scheduleFit);
          setTimeout(scheduleFit, 0);
          terminal.focus();
        } else {
          scheduleFit();
        }
      },
      onClose() {
        disposed = true;
        stopTimer();
        if (resizeTimer) clearTimeout(resizeTimer);
        resizeTimer = null;
        if (observer) observer.disconnect();
        observer = null;
        terminal.dispose();
        invoke('terminal_close', { terminalId, ...sessionArgs() }).catch(() => {});
      },
    };
  }

  function createPreviewTab(tab) {
    const page = create('div', 'preview-page');
    const header = create('header', 'preview-page-header');
    const icon = create('span', 'preview-page-icon');
    setIcon(icon, 'fileFilled');
    const heading = create('div', 'preview-page-heading');
    const title = create('h2', 'preview-page-title', tab.title || basenameOf(tab.path));
    const meta = create('p', 'preview-page-meta', tab.path || '');
    heading.append(title, meta);
    const actions = create('div', 'preview-page-actions');
    const openButton = create('button', 'preview-action', text('ui.workbench.open_native'));
    openButton.type = 'button';
    openButton.addEventListener('click', () => openWorkspaceFileNatively(tab.path));
    const openWithButton = create('button', 'preview-action', text('ui.workbench.open_with'));
    openWithButton.type = 'button';
    openWithButton.addEventListener('click', () => showOpenWithDialog(tab.path, openWithButton));
    actions.append(openButton, openWithButton);
    header.append(icon, heading, actions);
    const error = create('p', 'memory-error preview-error');
    error.hidden = true;
    error.setAttribute('role', 'alert');
    const content = create('div', 'preview-content');
    page.append(header, error, content);

    let loaded = false;
    let loading = false;
    const load = async () => {
      if (loading || loaded) return;
      loading = true;
      error.hidden = true;
      content.replaceChildren(create('p', 'files-note', text('ui.workbench.files_loading')));
      try {
        const file = await invoke('workspace_read', { path: tab.path, ...sessionArgs() });
        loaded = true;
        meta.textContent = `${file.path || tab.path} · ${formatText('ui.workbench.preview_meta', {
          bytes: String(file.bytes || 0),
        })}`;
        content.replaceChildren();
        if (file.binary) {
          content.append(
            create(
              'p',
              'files-note',
              formatText('ui.workbench.preview_binary', { bytes: String(file.bytes || 0) }),
            ),
          );
        } else {
          content.append(create('pre', 'preview-text', file.text || ''));
        }
      } catch (err) {
        content.replaceChildren();
        error.hidden = false;
        error.textContent = workspaceErrorText(err);
      } finally {
        loading = false;
      }
    };
    return {
      element: page,
      onShow() {
        load();
      },
    };
  }

  async function openWorkspaceFileNatively(path) {
    try {
      await invoke('open_workspace_file', { path, ...sessionArgs() });
    } catch (error) {
      showWorkspaceToast(workspaceErrorText(error));
    }
  }

  function setOpenWithError(message) {
    const node = $('openWithError');
    if (!node) return;
    node.hidden = !message;
    node.textContent = message || '';
  }

  function closeOpenWithDialog() {
    const modal = $('openWithModal');
    if (!modal || modal.hidden) return;
    modal.hidden = true;
    openWith.path = null;
    const trigger = openWith.trigger;
    openWith.trigger = null;
    if (trigger && trigger.isConnected) trigger.focus({ preventScroll: true });
  }

  async function showOpenWithDialog(path, trigger) {
    const modal = $('openWithModal');
    const list = $('openWithList');
    if (!modal || !list) return;
    openWith.path = path;
    openWith.trigger = trigger || document.activeElement;
    if ($('openWithPath')) $('openWithPath').textContent = path;
    setOpenWithError('');
    list.replaceChildren(create('p', 'open-with-note', text('ui.open_with.loading')));
    modal.hidden = false;
    const close = $('openWithClose');
    if (close) close.focus({ preventScroll: true });
    try {
      const apps = await invoke('list_open_with_applications');
      if (openWith.path !== path) return;
      const items = Array.isArray(apps) ? apps : [];
      list.replaceChildren();
      if (!items.length) {
        list.append(create('p', 'open-with-note', text('ui.open_with.empty')));
        return;
      }
      items.forEach((app) => {
        const item = create('button', 'open-with-item');
        item.type = 'button';
        item.append(
          create('span', 'open-with-name', app.name || basenameOf(app.path || '')),
          create('span', 'open-with-app-path', app.path || ''),
        );
        item.addEventListener('click', async () => {
          item.disabled = true;
          setOpenWithError('');
          try {
            await invoke('open_workspace_file_with', { path, application: app.path, ...sessionArgs() });
            closeOpenWithDialog();
          } catch (error) {
            item.disabled = false;
            setOpenWithError(workspaceErrorText(error));
          }
        });
        list.append(item);
      });
    } catch (error) {
      if (openWith.path !== path) return;
      list.replaceChildren();
      setOpenWithError(workspaceErrorText(error));
    }
  }

  function basenameOf(path) {
    const parts = String(path).split('/').filter(Boolean);
    return parts.length ? parts[parts.length - 1] : String(path);
  }

  function openResource(address) {
    if (typeof address === 'string' && address.startsWith('control://')) {
      const section = address.slice('control://'.length).split('/')[0];
      shell.openControl(section);
      return true;
    }
    const target = resolveResource(address);
    if (!target) return false;
    if (target.type === 'file') {
      shell.openFile(target.path);
      return true;
    }
    if (target.type === 'page') {
      shell.openPage(target.page);
      return true;
    }
    return false;
  }

  /* ---------- control center navigation ---------- */

  function setModelStatus(message) {
    const node = $('modelStatus');
    if (!node) return;
    node.hidden = !message;
    node.textContent = message || '';
  }

  function setModelError(message) {
    const node = $('modelError');
    if (!node) return;
    node.hidden = !message;
    node.textContent = message || '';
  }

  function populateModelForm() {
    const provider = state.provider || {};
    const select = $('modelProvider');
    if (select) select.value = provider.provider_id || 'deepseek';
    if ($('modelEndpoint')) $('modelEndpoint').value = provider.endpoint || '';
    if ($('modelNameInput')) $('modelNameInput').value = provider.model_name || '';
    if ($('modelKeyInput')) $('modelKeyInput').value = '';
    const current = $('modelCurrent');
    if (current) {
      if (provider.mode === 'configured') {
        current.textContent = formatText('ui.provider.configured', {
          model: provider.model_name || provider.provider_id || '',
        });
      } else if (provider.mode === 'development') {
        current.textContent = text('ui.provider.development');
      } else {
        current.textContent = text('ui.provider.unconfigured');
      }
    }
    setModelStatus('');
    setModelError('');
  }

  async function updateModel(event) {
    event.preventDefault();
    if (state.busy) return;
    const endpoint = $('modelEndpoint').value.trim();
    const modelName = $('modelNameInput').value.trim();
    const providerId = $('modelProvider').value;
    const apiKey = $('modelKeyInput').value.trim();
    if (!apiKey) {
      setModelError(text('ui.setup.error_key'));
      $('modelKeyInput').focus({ preventScroll: true });
      return;
    }
    if (!endpoint || !modelName) {
      setModelError(text('ui.setup.error_connect'));
      return;
    }
    setModelError('');
    setModelStatus('');
    const submit = $('modelSubmit');
    if (submit) submit.disabled = true;
    try {
      const bootstrap = await invoke('configure_provider', {
        input: {
          endpoint,
          model_name: modelName,
          provider_id: providerId,
          api_key: apiKey,
        },
      });
      applyBootstrap(bootstrap);
      await renderProvider();
      await loadProjectOverview();
      await loadHistory();
      await loadQuestions();
      populateModelForm();
      setModelStatus(text('ui.control.model.updated'));
    } catch (_) {
      setModelError(text('ui.setup.error_connect'));
    } finally {
      if (submit) submit.disabled = false;
    }
  }

  async function loadDiagnostics() {
    const status = $('diagnosticsStatus');
    if (!status) return;
    try {
      const configError = await invoke('mcp_config_error').catch(() => false);
      status.textContent = configError ? text('ui.mcp.config_error') : text('ui.control.diagnostics.ok');
    } catch (_) {
      status.textContent = text('ui.control.diagnostics.ok');
    }
  }

  function activateControlSection(section) {
    if (section === 'projects') {
      showProjectsStatus('');
      showProjectsError('');
      renderProjectsControl();
      loadProjectOverview();
    } else if (section === 'trips') {
      showTripStatus('');
      showTripError('');
      renderTripSelect();
      loadTripContractAndTrips();
    } else if (section === 'memory') {
      renderMemoryList();
      renderMemoryCandidates();
      loadMemoryScopeOptions();
      loadMemoryCandidates();
      const input = $('memorySearchInput');
      if (input) input.focus({ preventScroll: true });
    } else if (section === 'skills') {
      showSkillsStatus('');
      renderSkillsList();
      loadSkills(false);
    } else if (section === 'connections') {
      renderMcpList();
      loadMcp();
    } else if (section === 'model') {
      populateModelForm();
    } else if (section === 'permissions') {
      renderPermissionMode();
    } else if (section === 'diagnostics') {
      loadDiagnostics();
    }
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

  function memoryScopeFromIndex(value) {
    const option = state.memoryScopes[Number(value)];
    if (!option) return { kind: '', id: '' };
    return {
      kind: option.scope_kind || '',
      id: option.scope_id || '',
    };
  }

  function memoryScopeOptionLabel(option) {
    if (!option || !option.scope_kind) return text('ui.memory.scope.all');
    const kindLabel = text(`ui.memory.scope.${option.scope_kind}`, option.scope_kind);
    return option.scope_id && option.name ? `${kindLabel}: ${option.name}` : kindLabel;
  }

  function memoryScopeArgs() {
    const scope = state.memoryScope || { kind: '', id: '' };
    return {
      scopeKind: scope.kind || null,
      scopeId: scope.id || null,
    };
  }

  function memoryForgetLabel() {
    return (state.memoryScope || {}).kind
      ? text('ui.memory.forget_scope')
      : text('ui.memory.forget_all');
  }

  function resetMemoryForgetButton() {
    const button = $('memoryForgetBtn');
    if (!button) return;
    button.dataset.armed = '';
    button.classList.remove('danger');
    button.textContent = memoryForgetLabel();
  }

  async function loadMemoryScopeOptions() {
    const select = $('memoryScopeFilter');
    if (!select) return;
    let options = [];
    try {
      options = await invoke('memory_scope_options');
    } catch (_) {
      /* scope options fall back to the core defaults */
    }
    if (!Array.isArray(options) || options.length === 0) {
      options = [
        { scope_kind: null, scope_id: null, name: null },
        { scope_kind: 'global', scope_id: null, name: null },
      ];
    }
    const previous = state.memoryScope || { kind: '', id: '' };
    state.memoryScopes = options;
    select.replaceChildren();
    options.forEach((option, index) => {
      const node = create('option', '', memoryScopeOptionLabel(option));
      node.value = String(index);
      select.append(node);
    });
    const selected = options.findIndex(
      (option) =>
        (option.scope_kind || '') === (previous.kind || '') &&
        (option.scope_id || '') === (previous.id || ''),
    );
    const index = selected >= 0 ? selected : 0;
    select.value = String(index);
    state.memoryScope = memoryScopeFromIndex(index);
  }

  function memoryScopeLabel(item) {
    if (!item || !item.scope_kind) return '—';
    const kind = String(item.scope_kind);
    return item.scope_id ? `${kind}: ${item.scope_id}` : kind;
  }

  function renderMemoryCandidates() {
    const section = $('memoryCandidates');
    const list = $('memoryCandidateList');
    if (!section || !list) return;
    list.replaceChildren();
    const selected = state.memoryScope || { kind: '', id: '' };
    const candidates = (Array.isArray(state.memoryCandidates) ? state.memoryCandidates : []).filter(
      (item) => {
        if (!selected.kind) return true;
        if (item.scope_kind !== selected.kind) return false;
        return selected.kind === 'global' || item.scope_id === selected.id;
      },
    );
    section.hidden = candidates.length === 0;
    candidates.forEach((item) => list.append(memoryCandidateCard(item)));
  }

  function memoryCandidateCard(item) {
    const article = create('article', 'memory-item memory-candidate');
    const head = create('div', 'memory-item-head');
    const sensitivity = item.sensitivity || 'normal';
    const cue = `${item.kind || 'fact'} · ${text(`ui.memory.sensitivity.${sensitivity}`, sensitivity)}`;
    head.append(
      create('span', 'memory-kind', cue),
      create('span', 'memory-time', formatMemoryTime(item.updated_at)),
    );
    article.append(head, create('p', 'memory-content', item.content || ''));
    const actions = create('div', 'memory-actions');
    const confirm = create('button', 'memory-action memory-confirm', text('ui.memory.confirm'));
    confirm.type = 'button';
    const edit = create('button', 'memory-action', text('ui.memory.edit'));
    edit.type = 'button';
    edit.addEventListener('click', () => {
      appendMemoryEditForm(item, article, (updated) => {
        state.memoryCandidates = state.memoryCandidates.map((entry) =>
          entry.memory_id === item.memory_id ? updated : entry,
        );
        renderMemoryCandidates();
      });
    });
    const dismiss = create('button', 'memory-action', text('ui.memory.dismiss'));
    dismiss.type = 'button';
    const settle = async (command, statusKey) => {
      confirm.disabled = true;
      dismiss.disabled = true;
      try {
        await invoke(command, { memoryId: item.memory_id });
        state.memoryCandidates = state.memoryCandidates.filter(
          (entry) => entry.memory_id !== item.memory_id,
        );
        showMemoryError('');
        showMemoryStatus(text(statusKey));
        renderMemoryCandidates();
        if (state.memoryQuery) {
          const matches = await invoke('memory_search', {
            query: state.memoryQuery,
            limit: 20,
          });
          state.memoryItems = Array.isArray(matches) ? matches : [];
          renderMemoryList();
        }
      } catch (error) {
        confirm.disabled = false;
        dismiss.disabled = false;
        showMemoryError(memoryErrorText(error));
      }
    };
    confirm.addEventListener('click', () => settle('memory_confirm', 'memory.confirmed'));
    dismiss.addEventListener('click', () => settle('memory_dismiss', 'memory.dismissed'));
    actions.append(confirm, edit, dismiss);
    article.append(actions);
    return article;
  }

  async function loadMemoryCandidates() {
    try {
      const candidates = await invoke('memory_candidates', { limit: 20 });
      state.memoryCandidates = Array.isArray(candidates) ? candidates : [];
      renderMemoryCandidates();
    } catch (error) {
      showMemoryError(memoryErrorText(error));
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
    const confidence =
      typeof item.confidence === 'number' ? `${Math.round(item.confidence * 100)}%` : '—';
    const sensitivity = item.sensitivity || 'normal';
    let sensitivityLabel = text(`ui.memory.sensitivity.${sensitivity}`, sensitivity);
    if (item.redacted) sensitivityLabel += ` · ${text('ui.memory.redacted')}`;
    const rows = [
      [text('ui.memory.id'), item.memory_id || '—'],
      [text('ui.memory.status'), item.status || 'active'],
      [text('ui.memory.sensitivity'), sensitivityLabel],
      [text('ui.memory.source'), item.source_ref || '—'],
      [text('ui.memory.updated'), formatMemoryTime(item.updated_at)],
      [text('ui.memory.confidence'), confidence],
    ];
    if (item.valid_to) {
      rows.push([text('ui.memory.valid_until'), formatMemoryTime(item.valid_to)]);
    }
    rows.push(
      [text('ui.memory.scope'), memoryScopeLabel(item)],
      [
        text('ui.memory.last_used'),
        item.last_used_at ? formatMemoryTime(item.last_used_at) : '—',
      ],
      [text('ui.memory.use_count'), String(item.use_count || 0)],
    );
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
    const edit = create('button', 'memory-action', text('ui.memory.edit'));
    edit.type = 'button';
    edit.addEventListener('click', () => {
      appendMemoryEditForm(item, article, (updated) => {
        const index = state.memoryItems.findIndex((entry) => entry.memory_id === item.memory_id);
        if (index >= 0) state.memoryItems[index] = updated;
        renderMemoryList();
      });
    });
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
    actions.append(inspect, edit, remove);
    article.append(actions);
    return article;
  }

  function appendMemoryEditForm(item, article, onSaved) {
    const existing = article.querySelector('.memory-edit-form');
    if (existing) {
      existing.remove();
      return;
    }
    const form = create('form', 'memory-edit-form');
    const input = create('input', 'memory-edit-input');
    input.type = 'text';
    input.value = item.content || '';
    input.maxLength = 4096;
    input.setAttribute('aria-label', text('ui.memory.edit'));
    const sensitivity = create('select', 'memory-edit-sensitivity');
    for (const value of ['normal', 'sensitive']) {
      const option = create('option', '', text(`ui.memory.sensitivity.${value}`));
      option.value = value;
      option.selected = (item.sensitivity || 'normal') === value;
      sensitivity.append(option);
    }
    const save = create('button', 'memory-action memory-confirm', text('ui.memory.save_edit'));
    save.type = 'submit';
    const cancel = create('button', 'memory-action', text('ui.memory.cancel_edit'));
    cancel.type = 'button';
    cancel.addEventListener('click', () => form.remove());
    form.append(input, sensitivity, save, cancel);
    form.addEventListener('submit', async (event) => {
      event.preventDefault();
      const content = input.value.trim();
      if (!content) return;
      save.disabled = true;
      try {
        const updated = await invoke('memory_update', {
          memoryId: item.memory_id,
          content,
          sensitivity: sensitivity.value,
        });
        form.remove();
        showMemoryError('');
        showMemoryStatus(text('memory.updated'));
        onSaved(updated);
      } catch (error) {
        save.disabled = false;
        showMemoryError(memoryErrorText(error));
      }
    });
    article.append(form);
    input.focus({ preventScroll: true });
  }

  async function loadMemories(query) {
    if (state.memoryBusy) return;
    state.memoryBusy = true;
    updateMemoryBusy();
    showMemoryError('');
    try {
      const matches = await invoke('memory_search', {
        query,
        limit: 20,
        ...memoryScopeArgs(),
      });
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
      const kind = $('memoryCaptureKind')?.value || 'fact';
      const sensitivity = $('memoryCaptureSensitivity').value || 'normal';
      const sourceRefInput = $('memoryCaptureSourceRef');
      const sourceRef = sourceRefInput ? sourceRefInput.value.trim() : '';
      const scope = state.memoryScope || { kind: '', id: '' };
      const created = await invoke('memory_capture', {
        content,
        kind,
        scopeKind: scope.kind || null,
        scopeId: scope.id || null,
        sensitivity,
        sourceRef: sourceRef || null,
      });
      input.value = '';
      if (sourceRefInput) sourceRefInput.value = '';
      if (state.memoryQuery) {
        const matches = await invoke('memory_search', {
          query: state.memoryQuery,
          limit: 20,
          ...memoryScopeArgs(),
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

  /* ---------- trips ---------- */

  function showTripStatus(message) {
    const node = $('tripStatus');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function showTripError(message) {
    const node = $('tripError');
    node.hidden = !message;
    node.textContent = message || '';
  }

  function tripErrorMessage(error) {
    if (error && typeof error.message === 'string' && error.message) return error.message;
    return text('error.generic');
  }

  function tripDateInputValue(value) {
    if (!value) return '';
    const date = new Date(value);
    if (Number.isNaN(date.getTime())) return '';
    const pad = (number) => String(number).padStart(2, '0');
    return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
  }

  function tripDateIso(input) {
    const value = input && typeof input.value === 'string' ? input.value.trim() : '';
    if (!value) return null;
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? null : date.toISOString();
  }

  function tripField(labelKey, control) {
    const label = create('label', 'field');
    label.append(create('span', '', text(labelKey)), control);
    return label;
  }

  function tripTextInput(value, placeholder = '') {
    const input = create('input');
    input.type = 'text';
    input.value = value || '';
    if (placeholder) input.placeholder = placeholder;
    return input;
  }

  function tripDateInput(value) {
    const input = create('input');
    input.type = 'datetime-local';
    input.value = tripDateInputValue(value);
    return input;
  }

  async function ensureTripContract() {
    if (state.tripContract) return state.tripContract;
    state.tripContract = await invoke('trip_contract');
    return state.tripContract;
  }

  async function loadTripContractAndTrips() {
    try {
      await ensureTripContract();
      await loadTrips();
    } catch (error) {
      showTripError(tripErrorMessage(error));
    }
  }

  function tripOperation(name) {
    const operations = state.tripContract && Array.isArray(state.tripContract.operations)
      ? state.tripContract.operations
      : [];
    if (!operations.includes(name)) {
      throw new Error(text('error.invalid_input'));
    }
    return name;
  }

  function tripContractList(key) {
    const values = state.tripContract && state.tripContract[key];
    return Array.isArray(values) ? values : [];
  }

  function tripSelectControl(options, value, labelPrefix) {
    const select = create('select');
    options.forEach((option) => {
      const node = create('option', '', text(`${labelPrefix}.${option}`, String(option)));
      node.value = option;
      select.append(node);
    });
    select.value = options.includes(value) ? value : options[0];
    return select;
  }

  function tripDateDisplay(value) {
    return value ? formatMemoryTime(value) : text('ui.trips.unscheduled');
  }

  function tripStatusLabel(prefix, status) {
    return text(`${prefix}.${status}`, String(status || ''));
  }

  function renderTripSelect() {
    const select = $('tripSelect');
    if (!select) return;
    select.replaceChildren();
    if (!state.trips.length) {
      const option = create('option', '', text('ui.trips.none'));
      option.value = '';
      select.append(option);
      select.disabled = true;
      return;
    }
    select.disabled = false;
    state.trips.forEach((trip) => {
      const option = create(
        'option',
        '',
        `${trip.title} · ${tripStatusLabel('ui.trips.status', trip.status)}`,
      );
      option.value = trip.trip_id;
      select.append(option);
    });
    select.value = state.selectedTripId || state.trips[0].trip_id;
  }

  async function loadTrips() {
    if (state.tripLoading) return;
    state.tripLoading = true;
    try {
      const contract = await ensureTripContract();
      const trips = await invoke('trips_list', { limit: contract.max_limit });
      state.trips = Array.isArray(trips) ? trips : [];
      if (!state.trips.some((trip) => trip.trip_id === state.selectedTripId)) {
        const preferred =
          state.trips.find((trip) => trip.status === 'active') ||
          state.trips.find((trip) => trip.status === 'planning') ||
          state.trips[0];
        state.selectedTripId = preferred ? preferred.trip_id : null;
      }
      renderTripSelect();
      if (state.selectedTripId) await loadTripDossier(state.selectedTripId);
      else {
        state.tripDossier = null;
        state.tripSuggestions = [];
        renderTripDossier();
      }
    } catch (error) {
      showTripError(tripErrorMessage(error));
    } finally {
      state.tripLoading = false;
    }
  }

  async function loadTripDossier(tripId) {
    const contract = await ensureTripContract();
    const [dossier, candidates] = await Promise.all([
      invoke('trip_dossier', { tripId, limit: contract.max_limit }),
      invoke('memory_candidates', { limit: 50 }).catch(() => []),
    ]);
    if (state.selectedTripId !== tripId) return;
    state.tripDossier = dossier;
    state.tripSuggestions = (Array.isArray(candidates) ? candidates : []).filter(
      (item) => item.scope_kind === 'trip' && item.scope_id === tripId,
    );
    renderTripDossier();
  }

  async function submitTripUpdate(input, statusKey) {
    showTripError('');
    showTripStatus('');
    try {
      const result = await invoke('trip_update', { input });
      state.tripEditingItineraryId = null;
      state.tripEditingBookingId = null;
      await loadTrips();
      showTripStatus(text(statusKey));
      return result;
    } catch (error) {
      showTripError(tripErrorMessage(error));
      return null;
    }
  }

  async function submitTripCreate(event) {
    event.preventDefault();
    showTripError('');
    showTripStatus('');
    const title = $('tripCreateTitle').value.trim();
    if (!title) {
      showTripError(text('error.invalid_input'));
      return;
    }
    const input = { operation: tripOperation('create_trip'), title };
    const destination = $('tripCreateDestination').value.trim();
    if (destination) input.destination = destination;
    const timezone = $('tripCreateTimezone').value.trim();
    if (timezone) input.timezone = timezone;
    const starts = tripDateIso($('tripCreateStarts'));
    if (starts) input.starts_at = starts;
    const ends = tripDateIso($('tripCreateEnds'));
    if (ends) input.ends_at = ends;
    try {
      const result = await invoke('trip_update', { input });
      $('tripCreateForm').hidden = true;
      $('tripCreateForm').reset();
      state.selectedTripId = result && result.trip ? result.trip.trip_id : null;
      state.tripEditingItineraryId = null;
      state.tripEditingBookingId = null;
      await loadTrips();
      showTripStatus(text('ui.trips.saved'));
    } catch (error) {
      showTripError(tripErrorMessage(error));
    }
  }

  function renderTripDossier() {
    const root = $('tripDossier');
    if (!root) return;
    root.replaceChildren();
    const dossier = state.tripDossier;
    if (!dossier) {
      root.append(create('div', 'trip-empty', text(state.trips.length ? 'ui.trips.select' : 'ui.trips.none')));
      return;
    }
    if (state.tripSuggestions.length) root.append(renderTripSuggestions());
    root.append(renderTripDetails(dossier.trip));
    root.append(renderTripTravelers(dossier));
    root.append(renderTripItinerary(dossier));
    root.append(renderTripBookings(dossier));
    root.append(renderTripTasks(dossier));
    root.append(renderTripEvents(dossier.events || []));
  }

  function renderTripSuggestions() {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.memory.candidates_title')));
    state.tripSuggestions.forEach((item) => {
      const article = create('article', 'memory-item memory-candidate');
      article.append(create('p', 'memory-content', item.content || ''));
      const actions = create('div', 'memory-actions');
      const confirm = create('button', 'memory-action memory-confirm', text('ui.memory.confirm'));
      confirm.type = 'button';
      const dismiss = create('button', 'memory-action', text('ui.memory.dismiss'));
      dismiss.type = 'button';
      const settle = async (command, statusKey) => {
        confirm.disabled = true;
        dismiss.disabled = true;
        try {
          await invoke(command, { memoryId: item.memory_id });
          await loadTripDossier(state.selectedTripId);
          showTripError('');
          showTripStatus(text(statusKey));
        } catch (error) {
          confirm.disabled = false;
          dismiss.disabled = false;
          showTripError(tripErrorMessage(error));
        }
      };
      confirm.addEventListener('click', () => settle('memory_confirm', 'memory.confirmed'));
      dismiss.addEventListener('click', () => settle('memory_dismiss', 'memory.dismissed'));
      actions.append(confirm, dismiss);
      article.append(actions);
      section.append(article);
    });
    return section;
  }

  function renderTripDetails(trip) {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.trips.details')));
    const form = create('form', 'trip-inline-form');
    form.autocomplete = 'off';
    const title = tripTextInput(trip.title);
    const destination = tripTextInput(trip.destination || '');
    const timezone = tripTextInput(trip.timezone || '', 'Asia/Tokyo');
    const starts = tripDateInput(trip.starts_at);
    const ends = tripDateInput(trip.ends_at);
    const status = tripSelectControl(
      tripContractList('trip_statuses'),
      trip.status,
      'ui.trips.status',
    );
    const grid = create('div', 'trip-grid');
    grid.append(
      tripField('ui.trips.title_label', title),
      tripField('ui.trips.destination', destination),
      tripField('ui.trips.starts_at', starts),
      tripField('ui.trips.ends_at', ends),
      tripField('ui.trips.timezone', timezone),
      tripField('ui.trips.status', status),
    );
    const actions = create('div', 'memory-actions');
    const save = create('button', 'memory-submit', text('ui.trips.save'));
    save.type = 'submit';
    actions.append(save);
    form.append(grid, actions);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const trimmed = title.value.trim();
      if (!trimmed) {
        showTripError(text('error.invalid_input'));
        return;
      }
      const input = {
        operation: tripOperation('update_trip'),
        trip_id: trip.trip_id,
        title: trimmed,
        status: status.value,
      };
      if (destination.value.trim()) input.destination = destination.value.trim();
      if (timezone.value.trim()) input.timezone = timezone.value.trim();
      const start = tripDateIso(starts);
      if (start) input.starts_at = start;
      const end = tripDateIso(ends);
      if (end) input.ends_at = end;
      submitTripUpdate(input, 'ui.trips.saved');
    });
    section.append(form);
    return section;
  }

  function renderTripTravelers(dossier) {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.trips.travelers')));
    const travelers = dossier.travelers || [];
    if (!travelers.length) {
      section.append(create('div', 'trip-empty', text('ui.trips.travelers_empty')));
    }
    travelers.forEach((traveler) => {
      const line = traveler.relationship
        ? `${traveler.name} · ${traveler.relationship}`
        : traveler.name;
      section.append(create('p', 'trip-item-meta', line));
    });
    const form = create('form', 'trip-inline-form');
    form.autocomplete = 'off';
    const name = tripTextInput('');
    const relationship = tripTextInput('');
    const grid = create('div', 'trip-grid');
    grid.append(
      tripField('ui.trips.traveler_name', name),
      tripField('ui.trips.traveler_relationship', relationship),
    );
    const actions = create('div', 'memory-actions');
    const add = create('button', 'memory-submit', text('ui.trips.add_traveler'));
    add.type = 'submit';
    actions.append(add);
    form.append(grid, actions);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const trimmed = name.value.trim();
      if (!trimmed) {
        showTripError(text('error.invalid_input'));
        return;
      }
      const input = {
        operation: tripOperation('save_traveler'),
        trip_id: dossier.trip.trip_id,
        name: trimmed,
      };
      if (relationship.value.trim()) input.relationship = relationship.value.trim();
      submitTripUpdate(input, 'ui.trips.saved');
    });
    section.append(form);
    return section;
  }

  function renderTripItinerary(dossier) {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.trips.itinerary')));
    const items = dossier.itinerary_items || [];
    if (!items.length) {
      section.append(create('div', 'trip-empty', text('ui.trips.itinerary_empty')));
    }
    items.forEach((item) => {
      const card = create('article', 'memory-item');
      const head = create('div', 'memory-item-head');
      head.append(
        create(
          'span',
          'memory-kind',
          `${tripStatusLabel('ui.trips.item_status', item.status)} · ${item.position}`,
        ),
        create('span', 'memory-time', tripDateDisplay(item.starts_at)),
      );
      card.append(head, create('p', 'memory-content', item.title));
      const meta = [
        item.location,
        item.ends_at ? `${text('ui.trips.ends_at')}: ${tripDateDisplay(item.ends_at)}` : '',
      ]
        .filter(Boolean)
        .join(' · ');
      if (meta) card.append(create('p', 'trip-item-meta', meta));
      const actions = create('div', 'trip-item-actions');
      const edit = create('button', 'memory-action', text('ui.trips.edit'));
      edit.type = 'button';
      edit.addEventListener('click', () => {
        state.tripEditingItineraryId = item.itinerary_item_id;
        renderTripDossier();
      });
      actions.append(edit);
      card.append(actions);
      section.append(card);
    });
    const editing = state.tripEditingItineraryId
      ? items.find((item) => item.itinerary_item_id === state.tripEditingItineraryId)
      : null;
    const form = create('form', 'trip-inline-form');
    form.autocomplete = 'off';
    const title = tripTextInput(editing ? editing.title : '');
    const location = tripTextInput(editing ? editing.location || '' : '');
    const starts = tripDateInput(editing ? editing.starts_at : null);
    const ends = tripDateInput(editing ? editing.ends_at : null);
    const status = tripSelectControl(
      tripContractList('itinerary_statuses'),
      editing ? editing.status : 'planned',
      'ui.trips.item_status',
    );
    const position = tripTextInput(editing ? String(editing.position) : '0');
    position.type = 'number';
    position.min = '0';
    position.max = String(state.tripContract ? state.tripContract.max_position : 100000);
    const grid = create('div', 'trip-grid');
    grid.append(
      tripField('ui.trips.item_title', title),
      tripField('ui.trips.location', location),
      tripField('ui.trips.starts_at', starts),
      tripField('ui.trips.ends_at', ends),
      tripField('ui.trips.status', status),
      tripField('ui.trips.position', position),
    );
    const actions = create('div', 'memory-actions');
    const save = create('button', 'memory-submit', text(editing ? 'ui.trips.save' : 'ui.trips.add_item'));
    save.type = 'submit';
    actions.append(save);
    if (editing) {
      const cancel = create('button', 'memory-action', text('action.cancel'));
      cancel.type = 'button';
      cancel.addEventListener('click', () => {
        state.tripEditingItineraryId = null;
        renderTripDossier();
      });
      actions.append(cancel);
    }
    form.append(grid, actions);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const trimmed = title.value.trim();
      if (!trimmed) {
        showTripError(text('error.invalid_input'));
        return;
      }
      const input = {
        operation: tripOperation('save_itinerary_item'),
        trip_id: dossier.trip.trip_id,
        title: trimmed,
        status: status.value,
        position: Number.parseInt(position.value || '0', 10) || 0,
      };
      if (editing) input.record_id = editing.itinerary_item_id;
      if (location.value.trim()) input.location = location.value.trim();
      const start = tripDateIso(starts);
      if (start) input.starts_at = start;
      const end = tripDateIso(ends);
      if (end) input.ends_at = end;
      submitTripUpdate(input, 'ui.trips.saved');
    });
    section.append(form);
    return section;
  }

  function renderTripBookings(dossier) {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.trips.bookings')));
    const bookings = dossier.bookings || [];
    if (!bookings.length) {
      section.append(create('div', 'trip-empty', text('ui.trips.bookings_empty')));
    }
    bookings.forEach((booking) => {
      const card = create('article', 'memory-item');
      const head = create('div', 'memory-item-head');
      head.append(
        create(
          'span',
          'memory-kind',
          `${tripStatusLabel('ui.trips.booking_status', booking.status)} · ${tripStatusLabel('ui.trips.booking_kind', booking.kind)}`,
        ),
        create('span', 'memory-time', tripDateDisplay(booking.starts_at)),
      );
      card.append(head, create('p', 'memory-content', booking.title));
      const meta = [
        booking.provider,
        booking.confirmation_ref ? `${text('ui.trips.confirmation_ref')}: ${booking.confirmation_ref}` : '',
        booking.currency,
        booking.ends_at ? `${text('ui.trips.ends_at')}: ${tripDateDisplay(booking.ends_at)}` : '',
      ]
        .filter(Boolean)
        .join(' · ');
      if (meta) card.append(create('p', 'trip-item-meta', meta));
      const actions = create('div', 'trip-item-actions');
      const edit = create('button', 'memory-action', text('ui.trips.edit'));
      edit.type = 'button';
      edit.addEventListener('click', () => {
        state.tripEditingBookingId = booking.booking_id;
        renderTripDossier();
      });
      actions.append(edit);
      card.append(actions);
      section.append(card);
    });
    const editing = state.tripEditingBookingId
      ? bookings.find((booking) => booking.booking_id === state.tripEditingBookingId)
      : null;
    const form = create('form', 'trip-inline-form');
    form.autocomplete = 'off';
    const kind = tripSelectControl(
      tripContractList('booking_kinds'),
      editing ? editing.kind : 'flight',
      'ui.trips.booking_kind',
    );
    const title = tripTextInput(editing ? editing.title : '');
    const provider = tripTextInput(editing ? editing.provider || '' : '');
    const confirmationRef = tripTextInput(editing ? editing.confirmation_ref || '' : '');
    const currency = tripTextInput(editing ? editing.currency || '' : '', 'JPY');
    currency.maxLength = 3;
    const starts = tripDateInput(editing ? editing.starts_at : null);
    const ends = tripDateInput(editing ? editing.ends_at : null);
    const status = tripSelectControl(
      tripContractList('booking_statuses'),
      editing ? editing.status : 'planned',
      'ui.trips.booking_status',
    );
    const grid = create('div', 'trip-grid');
    grid.append(
      tripField('ui.trips.booking_kind', kind),
      tripField('ui.trips.booking_title', title),
      tripField('ui.trips.provider', provider),
      tripField('ui.trips.confirmation_ref', confirmationRef),
      tripField('ui.trips.currency', currency),
      tripField('ui.trips.starts_at', starts),
      tripField('ui.trips.ends_at', ends),
      tripField('ui.trips.status', status),
    );
    const actions = create('div', 'memory-actions');
    const save = create('button', 'memory-submit', text(editing ? 'ui.trips.save' : 'ui.trips.add_booking'));
    save.type = 'submit';
    actions.append(save);
    if (editing) {
      const cancel = create('button', 'memory-action', text('action.cancel'));
      cancel.type = 'button';
      cancel.addEventListener('click', () => {
        state.tripEditingBookingId = null;
        renderTripDossier();
      });
      actions.append(cancel);
    }
    form.append(grid, actions);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const trimmed = title.value.trim();
      if (!trimmed) {
        showTripError(text('error.invalid_input'));
        return;
      }
      const input = {
        operation: tripOperation('save_booking'),
        trip_id: dossier.trip.trip_id,
        kind: kind.value,
        title: trimmed,
        status: status.value,
      };
      if (editing) input.record_id = editing.booking_id;
      if (provider.value.trim()) input.provider = provider.value.trim();
      if (confirmationRef.value.trim()) input.confirmation_ref = confirmationRef.value.trim();
      if (currency.value.trim()) input.currency = currency.value.trim().toUpperCase();
      const start = tripDateIso(starts);
      if (start) input.starts_at = start;
      const end = tripDateIso(ends);
      if (end) input.ends_at = end;
      submitTripUpdate(input, 'ui.trips.saved');
    });
    section.append(form);
    return section;
  }

  function renderTripTasks(dossier) {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.trips.tasks')));
    const tasks = dossier.tasks || [];
    if (!tasks.length) {
      section.append(create('div', 'trip-empty', text('ui.trips.tasks_empty')));
    }
    tasks.forEach((task) => {
      const card = create('article', 'memory-item');
      const head = create('div', 'memory-item-head');
      head.append(
        create('span', 'memory-kind', tripStatusLabel('ui.trips.task_status', task.status)),
        create('span', 'memory-time', task.due_at ? `${text('ui.trips.due_at')}: ${tripDateDisplay(task.due_at)}` : ''),
      );
      card.append(head, create('p', 'memory-content', task.title));
      if (task.status !== 'cancelled') {
        const actions = create('div', 'trip-item-actions');
        const toggle = create(
          'button',
          'memory-action',
          text(task.status === 'done' ? 'ui.trips.reopen' : 'ui.trips.complete'),
        );
        toggle.type = 'button';
        toggle.addEventListener('click', () => {
          submitTripUpdate(
            {
              operation: tripOperation('save_task'),
              trip_id: dossier.trip.trip_id,
              record_id: task.task_id,
              status: task.status === 'done' ? 'open' : 'done',
            },
            'ui.trips.saved',
          );
        });
        actions.append(toggle);
        card.append(actions);
      }
      section.append(card);
    });
    const form = create('form', 'trip-inline-form');
    form.autocomplete = 'off';
    const title = tripTextInput('');
    const due = tripDateInput(null);
    const grid = create('div', 'trip-grid');
    grid.append(tripField('ui.trips.task_title', title), tripField('ui.trips.due_at', due));
    const actions = create('div', 'memory-actions');
    const add = create('button', 'memory-submit', text('ui.trips.add_task'));
    add.type = 'submit';
    actions.append(add);
    form.append(grid, actions);
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const trimmed = title.value.trim();
      if (!trimmed) {
        showTripError(text('error.invalid_input'));
        return;
      }
      const input = { operation: tripOperation('save_task'), trip_id: dossier.trip.trip_id, title: trimmed };
      const dueAt = tripDateIso(due);
      if (dueAt) input.due_at = dueAt;
      submitTripUpdate(input, 'ui.trips.saved');
    });
    section.append(form);
    return section;
  }

  function renderTripEvents(events) {
    const section = create('section', 'trip-section');
    section.append(create('h3', 'trip-section-title', text('ui.trips.events')));
    if (!events.length) {
      section.append(create('div', 'trip-empty', text('ui.trips.events_empty')));
      return section;
    }
    events.slice(0, 10).forEach((event) => {
      const summary =
        event && event.payload && typeof event.payload.summary === 'string'
          ? event.payload.summary
          : event.kind || '';
      section.append(
        create(
          'p',
          'trip-item-meta',
          `${formatMemoryTime(event.created_at)} · ${summary}`,
        ),
      );
    });
    return section;
  }

  async function exportMemory() {
    showMemoryError('');
    try {
      const items = await invoke('memory_export', memoryScopeArgs());
      const payload = JSON.stringify(
        { exported_at: new Date().toISOString(), memories: Array.isArray(items) ? items : [] },
        null,
        2,
      );
      const blob = new Blob([payload], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = url;
      link.download = 'soma-memory-export.json';
      document.body.appendChild(link);
      link.click();
      link.remove();
      URL.revokeObjectURL(url);
      showMemoryStatus(text('ui.memory.exported'));
    } catch (error) {
      showMemoryError(memoryErrorText(error));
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

  /* ---------- MCP ---------- */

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
    state.mcpBusy = false;
    setBusy(false);
    updateMcpBusy();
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
      payload = { serverId: server.id, uri: capability.name, ...sessionArgs() };
    } else if (capability.kind === 'prompt') {
      command = 'mcp_get_prompt';
      payload = { serverId: server.id, name: capability.name, arguments: args, ...sessionArgs() };
    } else if (capability.kind === 'skill') {
      command = 'mcp_load_remote_skill';
      payload = { serverId: server.id, name: capability.name, ...sessionArgs() };
    }
    if (!command) return;
    state.mcpBusy = true;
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
    showMcpError('');
    setBusy(true);
    try {
      const result = await invoke('mcp_read_remote_skill_file', {
        serverId: server.id,
        name: skill,
        path,
        ...sessionArgs(),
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

  /* ---------- turn lifecycle ---------- */

  function disableRetryButtons() {
    document.querySelectorAll('.retry-btn').forEach((button) => {
      button.disabled = true;
    });
  }

  async function requestCancel() {
    if (!state.busy || state.cancelRequested) return;
    const target = sessionTarget();
    setCancelRequested(true);
    setWorkingPhase('stopping');
    updateComposer();
    // 发送与取消命令可能并发；若本轮尚未安装取消句柄，短暂重试而不是静默失败。
    for (let attempt = 0; attempt < 20 && state.busy && isActiveTarget(target); attempt += 1) {
      try {
        if (await invoke('cancel_turn', targetArgs(target))) return;
      } catch (_) {
        // 重试结束后仍以服务端返回的回合状态为准。
      }
      await new Promise((resolve) => setTimeout(resolve, 25));
    }
    if (state.busy && isActiveTarget(target)) {
      // 无法安装取消句柄时恢复发送按钮和思考状态，允许再次尝试并继续显示后续输出。
      setCancelRequested(false);
      setWorkingPhase('thinking');
      updateComposer();
    }
  }

  async function startTurn(options) {
    if (state.busy) return;
    const target = sessionTarget();
    const mode = options.mode;
    const outgoing = mode === 'send' ? (options.text || '').trim() : null;
    if (mode === 'send' && !outgoing) return;
    setCancelRequested(false);
    setActiveStreamId(null);
    if (mode === 'send') sessionStore.setDraft('', target);
    removeStreamingDraft();
    removeLiveProcess();
    removeOptimisticUser();
    disableRetryButtons();
    document.querySelectorAll('.turn-feedback').forEach((row) => row.remove());
    if (mode === 'send') appendOptimisticUser(outgoing);
    setBusy(true);
    const interactionId = options.payload?.input?.batch_id || options.payload?.questionId;
    if (mode === 'question') {
      state.batchErrors.delete(interactionId);
      state.questionContinuations.set(target.sessionId, { id: interactionId, admitted: false, streaming: false });
      renderQuestions();
    }
    appendWorking();
    let turn;
    try {
      if (mode === 'send') {
        turn = await invoke('send_message', { input: outgoing, ...turnArgs(target) });
      } else if (mode === 'question') {
        turn = await invoke(options.command, { ...options.payload, ...turnArgs(target) });
      } else {
        turn = await invoke('retry_turn', turnArgs(target));
      }
    } catch (failure) {
      if (mode === 'question') {
        state.questionContinuations.delete(target.sessionId);
        sessionStore.setBusy(false, target);
        if (!isActiveTarget(target)) return;
        const selection = activeProjectSelection;
        removeWorking();
        setBusy(false);
        if (options.payload.input) {
          state.batchErrors.set(interactionId, questionErrorMessage(failure));
          if (failure?.code === 'question_conflict') state.batchDrafts.delete(interactionId);
        }
        await loadQuestions();
        if (!isActiveTarget(target, selection)) return;
        if (!options.payload.input) appendErrorCard(questionErrorMessage(failure), false);
        return;
      }
      if (failure?.code === 'workspace_changed') {
        // Pre-admission rejection: keep the user's input and busy cleared without touching the last turn.
        sessionStore.setBusy(false, target);
        if (!isActiveTarget(target)) return;
        removeWorking();
        removeOptimisticUser();
        if (mode === 'send') {
          sessionStore.setDraft(outgoing, target);
          const composer = $('composerInput');
          if (composer) composer.value = outgoing;
        }
        setBusy(false);
        appendErrorCard(failure.message || text('error.workspace_changed'), false);
        return;
      }
      turn = {
        request_id: '',
        session_id: target.sessionId,
        project_id: target.projectId,
        status: 'failed',
        error: { code: 'generic', message: text('error.generic') },
      };
    }
    if (mode === 'question') {
      state.questionContinuations.delete(target.sessionId);
      if (isActiveTarget(target) && !turn.error) {
        delete state.questionDrafts[interactionId];
        state.batchDrafts.delete(interactionId);
      }
    }
    await handleTurnResult(turn, target);
  }

  async function handleTurnResult(turn, target) {
    if (turn && typeof turn.session_id === 'string' && !responseMatchesTarget(turn, target)) return;
    sessionStore.completeTurn(target, turn && Array.isArray(turn.messages) ? { messages: turn.messages } : null);
    if (!isActiveTarget(target)) return;
    const selection = activeProjectSelection;
    // 取消点击若与正常完成竞态，以服务端已完成为准，避免把成功回合标成停止。
    const cancelled = !!turn && (turn.status === 'cancelled' || (state.cancelRequested && turn.status !== 'completed'));
    removeStreamingDraft();
    removeWorking();
    removeLiveProcess();
    removeOptimisticUser();
    setActiveStreamId(null);
    const messages = turn && Array.isArray(turn.messages) ? turn.messages : state.serverMessages;
    state.serverMessages = messages;
    if (messages.length) {
      const projected = projectConversation(messages);
      const lastTurn = projected[projected.length - 1];
      if (lastTurn) {
        const status = cancelled
          ? 'cancelled'
          : turn && typeof turn.status === 'string' && turn.status
            ? turn.status
            : 'completed';
        const durationMs =
          turn && turn.stats && typeof turn.stats.duration_ms === 'number'
            ? turn.stats.duration_ms
            : null;
        const hookRuns = turn && Array.isArray(turn.hook_runs) ? turn.hook_runs : [];
        state.turnMeta[lastTurn.id] = {
          status,
          durationMs,
          ...(hookRuns.length ? { hookRuns } : {}),
        };
      }
    }
    storeSessionMessages(state.serverMessages, state.turnMeta);
    renderThread();
    syncCompactionBoundary();
    updateEmptyState();
    updateWorkbenchViews();
    await loadQuestions();
    if (!isActiveTarget(target, selection)) return;
    if (turn && turn.stats && Number(turn.stats.compactions) > 0) {
      await refreshContextCheckpoint();
      if (!isActiveTarget(target, selection)) return;
    }

    if (cancelled) {
      appendNote(text('ui.turn.stopped'), formatTurnStats(turn.stats));
    } else if (turn.error) {
      const code = turn.error.code;
      const deepLink =
        code === 'mcp_error'
          ? 'control://connections'
          : code === 'credential_unavailable' || code === 'provider_unavailable'
            ? 'control://model'
            : null;
      appendErrorCard(turn.error.message || text('error.generic'), true, deepLink);
    } else if (turn.status === 'timed_out') {
      appendErrorCard(text('error.timeout'), true);
    } else if (turn.status === 'interrupted') {
      appendErrorCard(text('error.interrupted'), true);
    } else if (turn.status === 'failed') {
      appendErrorCard(text('error.generic'), true);
    }
    setBusy(false);
    document.querySelectorAll('.retry-btn').forEach((button) => {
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
    state.workspaceRoot = bootstrap && typeof bootstrap.workspace_root === 'string' ? bootstrap.workspace_root : '';
    applyStaticCopy();
    renderPermissionMode();
    updateWorkspaceChip();
    document.body.classList.remove('booting');
  }

  async function loadHistory() {
    const target = sessionTarget();
    const selection = activeProjectSelection;
    try {
      const messages = await invoke('history', targetArgs(target));
      if (!isActiveTarget(target, selection)) return;
      state.serverMessages = Array.isArray(messages) ? messages : [];
      state.turnMeta = {};
      storeSessionMessages(state.serverMessages, state.turnMeta);
      setActiveStreamId(null);
      removeLiveProcess();
      resetConversation($('thread'));
      $('thread').replaceChildren();
      renderThread();
      updateEmptyState();
      await refreshContextCheckpoint();
      if (isActiveTarget(target, selection)) updateWorkbenchViews();
    } catch (_) {
      if (!isActiveTarget(target, selection)) return;
      state.serverMessages = [];
      state.turnMeta = {};
      storeSessionMessages(state.serverMessages, state.turnMeta);
      setActiveStreamId(null);
      removeLiveProcess();
      resetConversation($('thread'));
      $('thread').replaceChildren();
      appendErrorCard(text('error.generic'), false);
      updateEmptyState();
      updateContextViews();
      updateWorkbenchViews();
    }
  }

  async function enterApp(bootstrap) {
    const selection = ++projectSelection;
    if (bootstrap) applyBootstrap(bootstrap);
    hideSetup();
    $('app').hidden = false;
    shell.refreshLayout();
    $('bootError').hidden = true;
    storeSessionMessages([], {});
    state.questions = [];
    state.questionDrafts = {};
    state.batchDrafts.clear();
    state.batchErrors.clear();
    state.hiddenQuestions = new Set();
    renderQuestions();
    state.workingEl = null;
    state.liveProcess = null;
    state.streamEl = null;
    state.streamText = '';
    setActiveStreamId(null);
    setCancelRequested(false);
    state.contextCheckpoint = null;
    state.contextError = '';
    state.compactedExpanded = false;
    state.memoryItems = [];
    state.memoryQuery = '';
    state.memoryBusy = false;
    $('memorySearchInput').value = '';
    $('memoryCaptureInput').value = '';
    showMemoryError('');
    showMemoryStatus('');
    updateMemoryBusy();
    state.skills = [];
    state.skillsBusy = false;
    showSkillsError('');
    showSkillsStatus('');
    updateSkillsBusy();
    state.mcpServers = [];
    state.mcpBusy = false;
    state.mcpConfirmRemove = null;
    state.mcpOutputs = {};
    state.mcpSkillFiles = {};
    state.mcpPromptArgs = {};
    showMcpError('');
    if ($('modelKeyInput')) $('modelKeyInput').value = '';
    setModelStatus('');
    setModelError('');
    resetConversation($('thread'));
    $('thread').replaceChildren();
    document.body.classList.remove('has-messages');
    setBusy(false);
    await renderProvider();
    await loadProjectOverview();
    const preference = readProjectPreference();
    const initialProjectId = resolveInitialProjectId(preference, state.projects);
    await activateProject(initialProjectId, selection, { focus: true });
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
    $('sendBtn').addEventListener('click', () => {
      if (state.busy) {
        requestCancel();
        return;
      }
      $('composerForm').requestSubmit();
    });
    $('composerForm').addEventListener('submit', (event) => {
      event.preventDefault();
      if (state.busy || !state.providerReady) return;
      const input = $('composerInput');
      const value = input.value.trim();
      if (!value) return;
      input.value = '';
      sessionStore.setDraft('');
      startTurn({ mode: 'send', text: value });
    });
    $('composerInput').addEventListener('input', (event) => {
      sessionStore.setDraft(event.target.value);
    });
    $('threadWrap').addEventListener('scroll', (event) => {
      sessionStore.setScrollTop(event.target.scrollTop);
    });
    $('composerInput').addEventListener('keydown', (event) => {
      // 显式处理 Enter 发送，避免依赖浏览器的隐式表单提交，并避开输入法组合态。
      if (event.key !== 'Enter' || event.shiftKey || event.isComposing) return;
      event.preventDefault();
      $('composerForm').requestSubmit();
    });
    $('projectChip').addEventListener('click', toggleProjectSwitcher);
    $('projectSearchInput').addEventListener('input', (event) => {
      if (!state.projectSwitcher) return;
      state.projectSwitcher.query = event.target.value || '';
      renderProjectSwitcher();
    });
    $('projectSearchInput').addEventListener('keydown', (event) => {
      if (event.key !== 'ArrowDown') return;
      const first = $('projectSwitcherList').querySelector('.project-switcher-option');
      if (first) {
        event.preventDefault();
        first.focus();
      }
    });
    $('projectSwitcherList').addEventListener('keydown', (event) => {
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      const options = Array.from(
        $('projectSwitcherList').querySelectorAll('.project-switcher-option'),
      );
      if (!options.length) return;
      event.preventDefault();
      const current = options.indexOf(document.activeElement);
      const offset = event.key === 'ArrowDown' ? 1 : -1;
      const next =
        current < 0
          ? offset > 0
            ? 0
            : options.length - 1
          : (current + offset + options.length) % options.length;
      options[next].focus();
    });
    $('projectSwitcherNewBtn').addEventListener('click', () => createProjectAndSwitch());
    if ($('projectsCreateBtn')) {
      $('projectsCreateBtn').addEventListener('click', () => createProjectAndSwitch());
    }
    document.addEventListener('click', (event) => {
      if (!state.projectSwitcher) return;
      const panel = $('projectSwitcher');
      const chip = $('projectChip');
      if (
        (panel && panel.contains(event.target)) ||
        (chip && chip.contains(event.target))
      ) {
        return;
      }
      closeProjectSwitcher({ restoreFocus: false });
    });
    $('memorySearchForm').addEventListener('submit', searchMemory);
    $('memoryCaptureForm').addEventListener('submit', captureMemory);
    $('memoryExportBtn').addEventListener('click', exportMemory);
    $('memoryForgetBtn').addEventListener('click', async () => {
      const button = $('memoryForgetBtn');
      if (button.dataset.armed !== 'true') {
        button.dataset.armed = 'true';
        button.classList.add('danger');
        button.textContent = text('ui.memory.confirm_forget');
        return;
      }
      button.disabled = true;
      try {
        await invoke('memory_forget', memoryScopeArgs());
        state.memoryItems = [];
        state.memoryCandidates = [];
        state.memoryQuery = '';
        renderMemoryList();
        renderMemoryCandidates();
        showMemoryError('');
        showMemoryStatus(text('ui.memory.forgotten'));
      } catch (error) {
        showMemoryError(memoryErrorText(error));
      } finally {
        button.disabled = false;
        resetMemoryForgetButton();
      }
    });
    $('memoryScopeFilter').addEventListener('change', (event) => {
      state.memoryScope = memoryScopeFromIndex(event.target.value);
      resetMemoryForgetButton();
      renderMemoryCandidates();
      if (state.memoryQuery) loadMemories(state.memoryQuery);
      else renderMemoryList();
    });
    $('tripNewBtn').addEventListener('click', () => {
      const form = $('tripCreateForm');
      form.hidden = !form.hidden;
      if (!form.hidden) $('tripCreateTitle').focus({ preventScroll: true });
    });
    $('tripCreateCancel').addEventListener('click', () => {
      $('tripCreateForm').hidden = true;
    });
    $('tripCreateForm').addEventListener('submit', submitTripCreate);
    $('tripSelect').addEventListener('change', (event) => {
      state.selectedTripId = event.target.value || null;
      state.tripEditingItineraryId = null;
      state.tripEditingBookingId = null;
      showTripError('');
      showTripStatus('');
      if (state.selectedTripId) {
        loadTripDossier(state.selectedTripId).catch((error) => showTripError(tripErrorMessage(error)));
      } else {
        state.tripDossier = null;
        state.tripSuggestions = [];
        renderTripDossier();
      }
    });
    $('skillsRefreshBtn').addEventListener('click', () => loadSkills(true));
    $('mcpRefreshBtn').addEventListener('click', () => loadMcp());
    $('workspaceChip').addEventListener('click', chooseWorkspaceFolder);
    $('workspaceChangeBtn').addEventListener('click', chooseWorkspaceFolder);
    $('controlFilter').addEventListener('input', (event) => {
      const query = event.target.value.trim().toLowerCase();
      document.querySelectorAll('.cc-nav-btn').forEach((button) => {
        button.hidden =
          query.length > 0 && !String(button.textContent || '').toLowerCase().includes(query);
      });
    });
    $('modelForm').addEventListener('submit', updateModel);
    const changePermissionMode = async (event) => {
      const mode = event.target.value;
      if (mode === state.permissionMode) return;
      event.target.disabled = true;
      try {
        await invoke('set_permission_mode', { mode });
        state.permissionMode = mode;
      } catch (_) {
        // 保存失败时回退到已持久化的设置。
      } finally {
        renderPermissionMode();
        updateComposer();
      }
    };
    $('permissionMode').addEventListener('change', changePermissionMode);
    $('composerPermissionMode').addEventListener('change', changePermissionMode);
    $('openWithClose').addEventListener('click', closeOpenWithDialog);
    $('openWithModal').addEventListener('click', (event) => {
      if (event.target === $('openWithModal')) closeOpenWithDialog();
    });
    document.addEventListener('keydown', (event) => {
      if (event.key !== 'Escape') return;
      if (!$('openWithModal').hidden) {
        closeOpenWithDialog();

      } else if (state.projectSwitcher) {
        closeProjectSwitcher();
      } else {
        shell.handleEscape();
      }
    });
  }

  async function boot() {
    state.pinnedProjects = loadPinnedProjects();
    shell.bind();
    bindEvents();
    try {
      if (!tauri.core || !tauri.event) throw new Error('Tauri IPC is unavailable');
      await Promise.all([listen('model-stream', handleModelStream)]);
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
