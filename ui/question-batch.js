import { create } from './dom.js';

export function renderQuestionBatch(batch, { draft, onEdit, onSave, onSubmit, text, formatText }) {
  const card = create('section', 'question-card question-batch');
  card.dataset.batchId = batch.batch_id;
  card.dataset.status = batch.status;
  card.setAttribute('aria-label', text('ui.question.batch.title'));
  card.append(create('p', 'question-title', text('ui.question.batch.title')));
  const open = batch.status === 'open';
  const editable = open && !batch.continuing && !batch.saving;
  if (!open) card.classList.add('resolved');
  const status = create('p', 'question-status');
  status.setAttribute('role', 'status');
  card.append(status);
  const entries = new Map(Object.entries(draft || batch.answers));
  let dirty = !!draft;
  const fields = new Map();
  const updateStatus = () => {
    if (batch.continuing) status.textContent = text('ui.question.continuing');
    else if (batch.saving) status.textContent = text('ui.question.batch.saving');
    else if (!open) status.textContent = text(`ui.question.batch.${batch.status}`);
    else status.textContent = formatText(
      !dirty && batch.revision > 0 ? 'ui.question.batch.progress_saved' : 'ui.question.batch.progress', {
      count: entries.size, total: batch.questions.length,
    });
  };
  const update = (id, answer) => {
    if (answer) entries.set(id, answer);
    else entries.delete(id);
    dirty = true;
    onEdit(Object.fromEntries(entries));
    updateStatus();
  };

  for (const question of batch.questions) {
    const field = create('fieldset', 'question-field');
    const legend = create('legend', 'question-prompt', question.prompt);
    if (!question.required && open) {
      legend.append(create('span', 'question-status question-optional', text('ui.question.batch.optional')));
    }
    field.append(legend);
    fields.set(question.id, field);
    card.append(field);

    const existing = entries.get(question.id);
    if (!editable) {
      if (existing?.status === 'skipped') {
        field.append(create('p', 'question-answer', text('ui.question.status.declined')));
      } else if (existing?.status === 'answered') {
        const labels = question.options.filter((option) => existing.selected.includes(option.id))
          .map((option) => option.label);
        if (existing.custom) labels.push(existing.custom);
        field.append(create('p', 'question-answer', labels.join(' · ')));
      }
      continue;
    }

    const selected = new Set(existing?.selected || []);
    let skipped = existing?.status === 'skipped';
    const optionButtons = new Map();
    const options = create('div', 'question-options');
    const input = question.allow_free_text ? create('input', 'question-input') : null;
    const skip = create('button', 'question-skip question-batch-item-skip');
    skip.type = 'button';
    const error = create('p', 'question-error', text('ui.question.batch.item_required'));
    error.setAttribute('role', 'alert');
    error.hidden = true;
    const sync = () => {
      for (const [id, button] of optionButtons) {
        button.setAttribute('aria-pressed', String(!skipped && selected.has(id)));
      }
      skip.setAttribute('aria-pressed', String(skipped));
      skip.textContent = text(skipped ? 'ui.question.batch.undo_skip' : 'ui.question.skip');
    };
    const commit = () => {
      const custom = input?.value.trim();
      const answer = skipped ? { status: 'skipped' }
        : selected.size || custom
          ? { status: 'answered', selected: [...selected], custom: custom || null }
          : null;
      error.hidden = true;
      field.removeAttribute('aria-invalid');
      update(question.id, answer);
      sync();
    };
    for (const option of question.options) {
      const button = create('button', 'question-option', option.label);
      button.type = 'button';
      if (option.description) button.title = option.description;
      if (option.id === question.recommended_option_id) {
        button.append(create('span', 'question-recommended', text('ui.question.batch.recommended')));
      }
      button.addEventListener('click', () => {
        skipped = false;
        const wasSelected = selected.has(option.id);
        if (!question.multi_select) selected.clear();
        if (wasSelected) selected.delete(option.id);
        else selected.add(option.id);
        commit();
      });
      optionButtons.set(option.id, button);
      options.append(button);
    }
    if (options.children.length) field.append(options);
    if (input) {
      input.type = 'text';
      input.maxLength = 4096;
      input.placeholder = text('ui.question.free_text_placeholder');
      input.setAttribute('aria-label', question.prompt);
      input.value = existing?.custom || '';
      input.addEventListener('input', () => {
        skipped = false;
        commit();
      });
      field.append(input);
    }
    skip.addEventListener('click', () => {
      skipped = !skipped;
      if (skipped) {
        selected.clear();
        if (input) input.value = '';
      }
      commit();
    });
    field.append(skip, error);
    sync();
  }

  updateStatus();
  if (batch.error) {
    const error = create('p', 'question-error', batch.error);
    error.setAttribute('role', 'alert');
    card.append(error);
  }
  if (editable) {
    if (batch.questions.some((question) => !question.required)) {
      card.append(create('p', 'question-status', text('ui.question.batch.optional_hint')));
    }
    const actions = create('div', 'question-actions');
    const save = create('button', 'question-later', text('ui.question.batch.save'));
    const submit = create('button', 'question-submit', text('ui.question.batch.continue'));
    save.type = 'button';
    submit.type = 'button';
    save.addEventListener('click', () => onSave(Object.fromEntries(entries)));
    submit.addEventListener('click', () => {
      const missing = batch.questions.find((question) => question.required && !entries.has(question.id));
      if (missing) {
        const field = fields.get(missing.id);
        field.setAttribute('aria-invalid', 'true');
        field.querySelector('.question-error').hidden = false;
        field.querySelector('input, button')?.focus();
        return;
      }
      onSubmit(Object.fromEntries(entries));
    });
    actions.append(save, submit);
    card.append(actions);
  }
  return card;
}
