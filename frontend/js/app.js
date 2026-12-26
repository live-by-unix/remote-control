/* Bootstrap, router, auth flow, WebSocket event dispatch. */
const App = (() => {
  const { el, toast } = UI;

  function show(view) {
    document.getElementById('setup-view').classList.toggle('hidden', view !== 'setup');
    document.getElementById('login-view').classList.toggle('hidden', view !== 'login');
    document.getElementById('page-view').classList.toggle('hidden', view !== 'page');
    document.getElementById('sidebar').style.display = view === 'page' ? '' : 'none';
    document.getElementById('logout-btn').classList.toggle('hidden', view !== 'page');
  }

  function currentPage() {
    const hash = location.hash.replace(/^#\//, '') || 'overview';
    return Pages.pages[hash] ? hash : 'overview';
  }

  async function navigate(page) {
    // Don't run page loaders while the app shell isn't visible (login,
    // setup, logged-out states) — they'd fire authenticated API calls that
    // can only fail (401/428) and spam the console.
    if (document.getElementById('page-view').classList.contains('hidden')) return;
    if (!Pages.pages[page]) page = 'overview';
    document.querySelectorAll('#nav a').forEach(a =>
      a.classList.toggle('active', a.dataset.page === page));
    document.getElementById('page-title').textContent = Pages.titles[page] || page;
    const actions = document.getElementById('page-actions');
    actions.innerHTML = '';
    const content = document.getElementById('page-content');
    content.innerHTML = '';
    try {
      await Pages.pages[page](content, actions);
    } catch (e) {
      content.innerHTML = '';
      content.appendChild(el('div', { class: 'empty' }, `Error loading page: ${e.message}`));
    }
  }

  async function boot() {
    // Setup status (public).
    let setup;
    try {
      setup = await Api.get('/api/setup');
    } catch (e) {
      document.getElementById('page-content').innerHTML = '';
      show('login');
      return;
    }
    if (setup.needs_setup) { show('setup'); return; }

    // Try a lightweight authed call to see if we have a session.
    try {
      const st = await Api.get('/api/status');
      // Restore the CSRF token after a page reload — it lives only in
      // memory and would otherwise be missing for every mutating request.
      if (st.session) Api.setSession(st.session);
      enterApp();
    } catch (e) {
      if (e.status === 401) show('login');
      else show('login');
    }
  }

  function enterApp() {
    show('page');
    WS.connect();
    navigate(currentPage());
  }

  // ---------- forms ----------
  document.getElementById('setup-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    const f = e.target;
    const err = document.getElementById('setup-error');
    err.textContent = '';
    if (f.password.value !== f.confirm.value) { err.textContent = 'Passwords do not match'; return; }
    try {
      const d = await Api.post('/api/setup', { username: f.username.value.trim(), password: f.password.value });
      Api.setSession(d);
      toast('Account created', 'ok');
      enterApp();
    } catch (ex) { err.textContent = ex.message; }
  });

  document.getElementById('login-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    const f = e.target;
    const err = document.getElementById('login-error');
    err.textContent = '';
    try {
      const d = await Api.post('/api/auth/login', { username: f.username.value.trim(), password: f.password.value });
      Api.setSession(d);
      enterApp();
    } catch (ex) { err.textContent = ex.message; }
  });

  document.getElementById('logout-btn').addEventListener('click', async () => {
    try { await Api.post('/api/auth/logout'); } catch {}
    Api.clearSession();
    WS.disconnect();
    show('login');
  });

  window.addEventListener('hashchange', () => navigate(currentPage()));

  // Auto-refresh read-only data pages so external changes (new Devin CLI
  // sessions, MCP edits, etc.) show up without a manual reload. Pages with
  // in-progress forms (prompt composer, config, security, settings) are
  // skipped to avoid wiping user input.
  const REFRESHABLE = new Set(['overview', 'instances', 'conversations', 'mcp']);
  function autoRefresh() {
    if (document.visibilityState !== 'visible') return;
    const page = currentPage();
    if (REFRESHABLE.has(page)) navigate(page);
  }
  setInterval(autoRefresh, 20000);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') autoRefresh();
  });
  window.addEventListener('rc:unauthorized', () => { WS.disconnect(); show('login'); });
  window.addEventListener('rc:setup-required', () => show('setup'));

  // ---------- WS events ----------
  WS.onEvent((ev) => {
    switch (ev.type) {
      case 'permission_request':
        showPermission(ev.request_id, ev.session_id, ev.params);
        break;
      case 'permission_resolved':
        document.getElementById('permission-root').innerHTML = '';
        break;
      case 'message':
        onLiveMessage(ev.session_id, ev.message);
        break;
      case 'session_update':
        onSessionUpdate(ev.session_id, ev.update);
        break;
      case 'acp_status':
        if (ev.status === 'ready') toast(`Devin agent ready (workspace ${ev.workspace_id})`, 'ok');
        break;
      case 'mcp_changed':
        // Pages re-fetch on navigation; also refresh if on mcp page.
        if (currentPage() === 'mcp') navigate('mcp');
        break;
      case 'log':
        if (ev.level === 'error') toast(ev.message, 'err');
        break;
    }
  });

  function showPermission(requestId, sessionId, params) {
    const root = document.getElementById('permission-root');
    const tool = params.toolCall || {};
    const options = params.options || [];
    const card = el('div', { class: 'permission-card' },
      el('h3', {}, `Permission requested — ${tool.title || tool.kind || 'tool call'}`),
      el('div', { class: 'muted mono' }, `session ${sessionId}`),
      tool.rawInput ? el('pre', {}, JSON.stringify(tool.rawInput, null, 2).slice(0, 2000)) : null,
      el('div', { class: 'opts' },
        ...options.map(o => el('button', {
          class: o.kind === 'reject_once' || o.kind === 'reject_always' ? 'danger' : 'primary',
          onclick: async () => {
            try {
              await Api.post(`/api/permissions/${requestId}`, { option_id: o.optionId || o.id });
              root.innerHTML = '';
            } catch (e) { toast(e.message, 'err'); }
          },
        }, o.name || o.optionId || o.id)),
        el('button', { class: 'ghost-btn', onclick: async () => {
          try { await Api.post(`/api/permissions/${requestId}`, {}); root.innerHTML = ''; }
          catch (e) { toast(e.message, 'err'); }
        } }, 'Dismiss')));
    root.innerHTML = '';
    root.appendChild(card);
  }

  // Live message streaming into the open conversation / prompt views.
  // promptsSent: sessionId -> [{text, ts}] registered by Prompt Center so we
  // can drop the ACP echo of a prompt we already rendered optimistically.
  const promptsSent = new Map();
  function noteSentPrompt(sessionId, text) {
    const arr = promptsSent.get(sessionId) || [];
    arr.push({ text, ts: Date.now() });
    promptsSent.set(sessionId, arr);
    if (promptsSent.size > 100) promptsSent.clear();
  }
  function isEcho(sessionId, message) {
    if (message.role !== 'user') return false;
    const arr = promptsSent.get(sessionId);
    if (!arr) return false;
    const idx = arr.findIndex(p => p.text === message.content && Date.now() - p.ts < 60000);
    if (idx >= 0) { arr.splice(idx, 1); return true; }
    return false;
  }
  // Streaming chunks are merged server-side into a single message row;
  // repeat WS events for the same id must update the bubble in place
  // rather than appending a duplicate.
  function upsertLiveMessage(msgs, message) {
    const existing = message.id != null
      ? msgs.querySelector(`[data-msg-id="${message.id}"]`)
      : null;
    const node = Pages.renderMessage(message);
    if (existing) existing.replaceWith(node);
    else msgs.appendChild(node);
    msgs.scrollTop = msgs.scrollHeight;
  }

  function onLiveMessage(sessionId, message) {
    if (isEcho(sessionId, message)) return;
    // Prompt center: append if this session is active.
    if (Pages.state.currentSessionId === sessionId) {
      const msgs = document.querySelector('#page-content .chat-messages');
      if (msgs) {
        upsertLiveMessage(msgs, message);
      }
      if (message.role === 'agent' || message.role === 'tool') {
        Pages.state.onPromptState && Pages.state.onPromptState(true);
      }
    }
    // Conversations detail view if open on this session.
    const detail = document.getElementById('conv-detail');
    if (detail && Pages.state.currentSessionId === sessionId) {
      const msgs = detail.querySelector('.chat-messages');
      if (msgs) {
        upsertLiveMessage(msgs, message);
      }
    }
  }

  function onSessionUpdate(sessionId, update) {
    const kind = update && update.sessionUpdate;
    if (kind === 'current_mode_update' || kind === 'session_info_update') {
      // lightweight: nothing critical to render live
    }
  }

  // Prompt running state toggling: when a prompt is accepted the server
  // returns 202; turn end isn't explicitly signaled, so we reset the
  // composer when an agent message with stopReason arrives — approximated
  // by re-enabling after idle. Simpler: server emits session_update; we
  // treat any 'session/update' after prompt as still running and reset on
  // next navigation. For better UX we listen for prompt response via a
  // custom event the send() flow sets up.
  let promptWatchdog = null;
  window.addEventListener('rc:prompt-started', () => {
    Pages.state.onPromptState && Pages.state.onPromptState(true);
    clearTimeout(promptWatchdog);
    promptWatchdog = setTimeout(() => {
      Pages.state.onPromptState && Pages.state.onPromptState(false);
    }, 10 * 60 * 1000);
  });

  return { boot, navigate, show, currentPage, noteSentPrompt };
})();

window.addEventListener('DOMContentLoaded', () => {
  // Intercept prompt sends to flip composer state.
  const origPost = Api.post.bind(Api);
  Api.post = async (path, body) => {
    const res = await origPost(path, body);
    if (typeof path === 'string' && path.endsWith('/prompts')) {
      window.dispatchEvent(new Event('rc:prompt-started'));
      // Re-enable composer when the turn finishes: poll session status lightly.
      const sid = path.split('/')[3];
      const poll = async () => {
        try {
          const d = await Api.get(`/api/sessions/${sid}`);
          if (d.session && d.session.status !== 'running') {
            Pages.state.onPromptState && Pages.state.onPromptState(false);
            return;
          }
        } catch { /* ignore */ }
        setTimeout(poll, 2500);
      };
      setTimeout(poll, 3000);
    }
    return res;
  };
  App.boot();
});
