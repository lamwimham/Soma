const invoke = (command, args = {}) => window.__TAURI__.core.invoke(command, args);

const state = {
  messages: {},
  locale: "en",
  skills: [],
};

const text = (key, fallback = "") => state.messages[key] || fallback || key;

function escapeHtml(value) {
  return String(value)
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}

function setStatus(value) {
  document.getElementById("status").textContent = value;
}

function applyMessages() {
  for (const element of document.querySelectorAll("[data-i18n]")) {
    const key = element.getAttribute("data-i18n");
    if (state.messages[key]) element.textContent = state.messages[key];
  }
  document.getElementById("memory-query").placeholder = text("ui.memory_placeholder");
  document.getElementById("memory-capture").placeholder = text("ui.memory_capture_placeholder");
}

function renderTimeline(messages) {
  const timeline = document.getElementById("timeline");
  if (!messages.length) {
    timeline.innerHTML = `<p class="empty">${escapeHtml(text("ui.timeline_empty"))}</p>`;
    return;
  }
  timeline.innerHTML = messages
    .map((message) => {
      const tools = message.tool_calls
        .map(
          (tool) => `
            <details class="tool ${tool.outcome}">
              <summary>${escapeHtml(
                text("timeline.tool_call").replace("{tool}", tool.name)
              )}</summary>
              <pre>${escapeHtml(tool.body || "")}</pre>
            </details>`
        )
        .join("");
      const who = message.role === "user" ? "You" : text("timeline.model_response");
      return `<article class="message ${message.role}">
        <header><strong>${escapeHtml(who)}</strong><time>${escapeHtml(
        new Date(message.created_at).toLocaleString(state.locale)
      )}</time></header>
        <p>${escapeHtml(message.text)}</p>
        ${tools}
      </article>`;
    })
    .join("");
  timeline.scrollTop = timeline.scrollHeight;
}

function renderSkills(skills) {
  const list = document.getElementById("skill-list");
  if (!skills.length) {
    list.innerHTML = `<li class="empty">${escapeHtml(text("ui.skill_empty"))}</li>`;
    return;
  }
  list.innerHTML = skills
    .map(
      (skill) => `<li>
        <strong>${escapeHtml(skill.name)}</strong>
        <span class="badge">${escapeHtml(skill.scope)}</span>
        <p class="muted">${escapeHtml(skill.description)}</p>
      </li>`
    )
    .join("");
}

function renderMemory(items) {
  const list = document.getElementById("memory-list");
  if (!items.length) {
    list.innerHTML = `<li class="empty">${escapeHtml(text("ui.memory_empty"))}</li>`;
    return;
  }
  list.innerHTML = items
    .map(
      (item) => `<li data-id="${escapeHtml(item.memory_id)}">
        <span class="badge">${escapeHtml(item.kind)}</span>
        <p>${escapeHtml(item.content)}</p>
        <button class="link delete-memory">${escapeHtml(text("action.delete"))}</button>
      </li>`
    )
    .join("");
  for (const button of list.querySelectorAll(".delete-memory")) {
    button.addEventListener("click", async (event) => {
      const id = event.target.closest("li").dataset.id;
      await invoke("memory_delete", { memoryId: id });
      await searchMemory();
    });
  }
}

function handleTurn(turn) {
  setStatus(text("status.ready"));
  if (turn.error) {
    const error = document.createElement("p");
    error.className = "error";
    error.textContent = `${turn.error.message} (${turn.error.code})`;
    document.getElementById("timeline").appendChild(error);
  }
  renderTimeline(turn.messages || []);
}

async function sendMessage() {
  const input = document.getElementById("input");
  const value = input.value.trim();
  if (!value) return;
  input.value = "";
  setStatus(text("status.thinking"));
  try {
    const turn = await invoke("send_message", { input: value });
    handleTurn(turn);
  } catch (error) {
    handleTurn({
      error: { code: "generic", message: String(error) },
      messages: await invoke("history"),
    });
  }
}

async function searchMemory() {
  const query = document.getElementById("memory-query").value.trim();
  if (!query) return;
  const items = await invoke("memory_search", { query, limit: 5 });
  renderMemory(items);
}

async function saveMemory() {
  const input = document.getElementById("memory-capture");
  const content = input.value.trim();
  if (!content) return;
  await invoke("memory_capture", { content });
  input.value = "";
  setStatus(text("ui.memory_saved_hint"));
}

async function retryTurn() {
  setStatus(text("status.thinking"));
  const turn = await invoke("retry_turn");
  handleTurn(turn);
}

async function boot() {
  const bootstrap = await invoke("bootstrap");
  state.messages = bootstrap.messages;
  state.locale = bootstrap.locale;
  state.skills = bootstrap.skills;
  applyMessages();
  document.getElementById("agent-did").textContent = bootstrap.agent_did;
  setStatus(text("status.ready"));
  renderSkills(bootstrap.skills);
  renderTimeline(await invoke("history"));
}

document.getElementById("send").addEventListener("click", sendMessage);
document.getElementById("input").addEventListener("keydown", (event) => {
  if ((event.metaKey || event.ctrlKey) && event.key === "Enter") sendMessage();
});
document.getElementById("memory-search").addEventListener("click", searchMemory);
document.getElementById("memory-save").addEventListener("click", saveMemory);
document.getElementById("retry").addEventListener("click", retryTurn);
document.getElementById("cancel").addEventListener("click", () => invoke("cancel_turn"));

boot().catch((error) => {
  document.getElementById("timeline").innerHTML = `<p class="error">${escapeHtml(
    String(error)
  )}</p>`;
});
