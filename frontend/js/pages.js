/* Page implementations for Remote-Control. */
const Pages = (() => {
  const { el, toast, esc, timeAgo, fmtTime, badge, modal, confirmDialog, loading, empty } = UI;

  // Shared caches refreshed by app.js
  const state = {
    workspaces: [],
    sessions: [],
    currentSessionId: null,
    wsId: null, // workspace id for prompt center
  };

  async function refreshWorkspaces() {
    const d = await Api.get('/api/workspaces');
    state.workspaces = d.workspaces || [];
    return state.workspaces;
  }
  function defaultWorkspace() {
    return state.workspaces.find(w => w.is_default) || state.workspaces[0] || null;
  }

  // ==================== Overview ====================
  async function overview(container) {
    loading(container);
    try {
      const [status, ws, sessions, devices, audit] = await Promise.all([
        Api.get('/api/status'),
        Api.get('/api/workspaces'),
        Api.get('/api/sessions?limit=8'),
        Api.get('/api/devices'),
        Api.get('/api/audit?limit=10'),
      ]);
      state.workspaces = ws.workspaces || [];
      const d = status;
      const grid = el('div', { class: 'grid cols-3' });
      const stat = (label, value, sub, cls='') => el('div', { class: 'stat' },
        el('div', { class: 'label' }, label),
        el('div', { class: `value ${cls}` }, String(value)),
        sub ? el('div', { class: 'sub' }, sub) : null);
      const devinOk = d.devin && d.devin.installed;
      grid.append(
        stat('Server', 'online', `v${d.server.version}`),
        stat('Devin CLI', devinOk ? (d.devin.authenticated ? 'connected' : 'installed') : 'not found',
          d.devin.version || 'install Devin CLI', devinOk && d.devin.authenticated ? '' : 'mono'),
        stat('Workspaces', d.counts.workspaces, ''),
        stat('Sessions', d.counts.sessions, `${d.counts.running_sessions} running`),
        stat('ACP agents', d.counts.acp_instances_ready, 'ready instances'),
        stat('Devices', (devices.devices || []).filter(x => !x.revoked_at).length, 'active'),
      );
      container.appendChild(grid);

      // Recent activity
      const act = el('div', { class: 'panel', style: 'margin-top:18px' },
        el('div', { class: 'panel-head' }, el('h2', {}, 'Recent activity'), el('span', { class: 'muted' }, 'audit log')),
        el('div', { class: 'panel-body flush' }));
      const body = act.querySelector('.panel-body');
      const entries = audit.entries || [];
      if (!entries.length) empty(body, 'No activity recorded yet.');
      for (const e of entries.slice(0, 12)) {
        body.appendChild(el('div', { class: 'list-row' },
          el('div', { class: 'grow' },
            el('div', { class: 'title mono' }, `${e.actor} · ${e.action}`),
            el('div', { class: 'sub' }, `${fmtTime(e.ts)}${e.detail ? ' — ' + String(e.detail).slice(0, 120) : ''}`))));
      }
      container.appendChild(act);

      // Recent sessions
      const sess = sessions.sessions || [];
      const sp = el('div', { class: 'panel', style: 'margin-top:18px' },
        el('div', { class: 'panel-head' }, el('h2', {}, 'Recent sessions'),
          el('a', { href: '#/conversations', style: 'font-size:12.5px;color:var(--accent);text-decoration:none' }, 'view all')),
        el('div', { class: 'panel-body flush' }));
      const sb = sp.querySelector('.panel-body');
      if (!sess.length) empty(sb, 'No sessions yet. Create one from Prompt Center.');
      for (const s of sess) {
        sb.appendChild(el('div', { class: 'list-row', style: 'cursor:pointer', onclick: () => { location.hash = '#/conversations'; Pages.openSession(s.id); } },
          el('div', { class: 'grow' },
            el('div', { class: 'title' }, s.title || s.id),
            el('div', { class: 'sub mono' }, `${s.id} · ${s.source} · ${timeAgo(s.updated_at)}`)),
          statusBadge(s.status)));
      }
      container.appendChild(sp);
    } catch (e) {
      container.innerHTML = '';
      container.appendChild(el('div', { class: 'empty' }, `Failed to load: ${e.message}`));
    }
  }

  function statusBadge(status) {
    const map = { running: ['running', 'green'], idle: ['idle', ''], error: ['error', 'red'], closed: ['closed', ''] };
    const [t, k] = map[status] || [status, ''];
    return badge(t, k);
  }

  // ==================== Instances (workspaces) ====================
  async function instances(container, actions) {
    await refreshWorkspaces();
    actions.appendChild(el('button', { class: 'primary', onclick: addWorkspaceDialog }, 'Add workspace'));
    const wrap = el('div', { class: 'panel' }, el('div', { class: 'panel-body flush' }));
    const body = wrap.querySelector('.panel-body');
    if (!state.workspaces.length) {
      empty(body, 'No workspaces registered. Add a directory to start managing Devin sessions there.');
    }
    for (const w of state.workspaces) {
      const sessions = await Api.get(`/api/workspaces/${w.id}/sessions`).catch(() => ({ sessions: [] }));
      const list = sessions.sessions || [];
      const row = el('div', { class: 'list-row', style: 'align-items:flex-start;padding:14px 16px' },
        el('div', { class: 'grow' },
          el('div', { style: 'display:flex;align-items:center;gap:8px;flex-wrap:wrap' },
            el('span', { class: 'title' }, w.name),
            w.is_default ? badge('default', 'blue') : null,
            badge(`${list.length} session${list.length === 1 ? '' : 's'}`, '')),
          el('div', { class: 'sub mono', style: 'margin-top:3px' }, w.path),
          el('div', { class: 'sub', style: 'margin-top:3px' },
            list.slice(0, 3).map(s => s.row ? (s.row.title || s.row.id) : (s.title || s.id)).join(' · ') || 'no sessions')),
        el('div', { style: 'display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end' },
          el('button', { class: 'ghost-btn small', onclick: () => setDefault(w.id) }, w.is_default ? 'Default' : 'Set default'),
          el('button', { class: 'ghost-btn small', onclick: () => browseSessions(w) }, 'Sessions'),
          el('button', { class: 'danger small', onclick: () => removeWorkspace(w) }, 'Remove')));
      body.appendChild(row);
    }
    container.appendChild(wrap);
  }

  function addWorkspaceDialog() {
    const input = el('input', { placeholder: '/absolute/path/to/project', value: '' });
    const nameInput = el('input', { placeholder: 'Name (optional)' });
    modal('Add workspace', el('div', {},
      el('label', {}, 'Directory path', input),
      el('label', {}, 'Display name', nameInput)), [
      el('button', { class: 'ghost-btn', onclick: (e) => e.target.closest('.modal-backdrop').remove() }, 'Cancel'),
      el('button', { class: 'primary', onclick: async (e) => {
        const path = input.value.trim();
        if (!path) return toast('Path required', 'err');
        try {
          await Api.post('/api/workspaces', { path, name: nameInput.value.trim() || null });
          document.getElementById('modal-root').innerHTML = '';
          toast('Workspace added', 'ok');
          App.navigate('instances');
        } catch (err) { toast(err.message, 'err'); }
      } }, 'Add'),
    ]);
    setTimeout(() => input.focus(), 50);
  }

  async function setDefault(id) {
    try { await Api.post(`/api/workspaces/${id}/default`); toast('Default workspace updated', 'ok'); App.navigate('instances'); }
    catch (e) { toast(e.message, 'err'); }
  }

  async function removeWorkspace(w) {
    if (!await confirmDialog(`Remove workspace "${w.name}"? Its sessions and metadata will be deleted from Remote-Control (Devin data is untouched).`, { danger: true, confirmLabel: 'Remove' })) return;
    try { await Api.del(`/api/workspaces/${w.id}`); toast('Workspace removed', 'ok'); App.navigate('instances'); }
    catch (e) { toast(e.message, 'err'); }
  }

  async function browseSessions(w) {
    const data = await Api.get(`/api/workspaces/${w.id}/sessions`).catch(e => ({ error: e.message }));
    const list = data.sessions || [];
    const body = el('div', {},
      el('p', { class: 'muted mono' }, w.path),
      el('div', { class: 'panel-body flush', style: 'margin-top:10px' }));
    const wrap = body.querySelector('.panel-body');
    if (data.error) empty(wrap, data.error);
    else if (!list.length) empty(wrap, 'No sessions found for this directory.');
    else for (const s of list) {
      const row = s.row || s;
      wrap.appendChild(el('div', { class: 'list-row' },
        el('div', { class: 'grow' },
          el('div', { class: 'title' }, row.title || row.id),
          el('div', { class: 'sub mono' }, `${row.id} · ${row.source || 'cli'} · ${timeAgo(row.updated_at || row.updatedAt)}`)),
        el('button', { class: 'ghost-btn small', onclick: async () => {
          document.getElementById('modal-root').innerHTML = '';
          try {
            await Api.post(`/api/sessions/${row.id}/load`, { workspace_id: w.id });
            toast('Session loaded', 'ok');
            Pages.openSession(row.id);
          } catch (e) { toast(e.message, 'err'); }
        } }, 'Open')));
    }
    modal(`Sessions — ${w.name}`, body);
  }

  // ==================== Conversations ====================
  let convFilter = { q: '', ws: null };

  async function conversations(container, actions) {
    await refreshWorkspaces();
    const bar = el('div', { class: 'form-row', style: 'margin-bottom:14px;align-items:center' },
      el('input', { id: 'conv-search', placeholder: 'Search sessions…', value: convFilter.q, oninput: (e) => { convFilter.q = e.target.value; renderList(); } }),
      el('select', { id: 'conv-ws', style: 'max-width:220px', onchange: (e) => { convFilter.ws = e.target.value ? Number(e.target.value) : null; renderList(); } },
        el('option', { value: '' }, 'All workspaces'),
        ...state.workspaces.map(w => el('option', { value: w.id, selected: convFilter.ws === w.id }, w.name))));
    container.appendChild(bar);
    const listWrap = el('div', { class: 'grid', style: 'grid-template-columns: 320px 1fr; gap:14px' });
    const listPanel = el('div', { class: 'panel' }, el('div', { class: 'panel-body flush', id: 'conv-list' }));
    const detailPanel = el('div', { class: 'panel', style: 'min-height:400px' },
      el('div', { class: 'panel-body', id: 'conv-detail' }, el('div', { class: 'empty' }, 'Select a session to view its conversation.')));
    listWrap.append(listPanel, detailPanel);
    container.appendChild(listWrap);

    async function renderList() {
      const params = new URLSearchParams({ limit: '200' });
      if (convFilter.q) params.set('q', convFilter.q);
      if (convFilter.ws) params.set('workspace_id', convFilter.ws);
      const data = await Api.get('/api/sessions?' + params).catch(() => ({ sessions: [] }));
      // The page may have been re-rendered (auto-refresh/navigation) while
      // the request was in flight — the old nodes are detached.
      const list = document.getElementById('conv-list');
      if (!list) return;
      state.sessions = data.sessions || [];
      list.innerHTML = '';
      if (!state.sessions.length) { empty(list, 'No sessions match.'); return; }
      const wsName = (id) => (state.workspaces.find(w => w.id === id) || {}).name || `ws ${id}`;
      for (const s of state.sessions) {
        list.appendChild(el('div', {
          class: 'list-row', style: 'cursor:pointer;flex-direction:column;align-items:stretch;gap:4px',
          onclick: () => openSessionDetail(s.id),
        },
          el('div', { style: 'display:flex;justify-content:space-between;gap:8px' },
            el('span', { class: 'title' }, s.title || s.id),
            statusBadge(s.status)),
          el('div', { class: 'sub mono' }, `${s.id} · ${wsName(s.workspace_id)} · ${timeAgo(s.updated_at)}`)));
      }
    }

    async function openSessionDetail(id) {
      state.currentSessionId = id;
      const detail = document.getElementById('conv-detail');
      if (!detail) return;
      detail.innerHTML = '';
      detail.appendChild(el('div', { class: 'empty' }, 'Loading…'));
      try {
        const data = await Api.get(`/api/sessions/${id}`);
        detail.innerHTML = '';
        const s = data.session;
        const head = el('div', { class: 'panel-head', style: 'border-top-left-radius:8px;border-top-right-radius:8px' },
          el('div', {},
            el('h2', { class: 'mono' }, s.title || s.id),
            el('div', { class: 'sub' }, `${s.id} · ${s.source} · ${s.cwd || ''}`)),
          el('div', { style: 'display:flex;gap:6px' },
            el('button', { class: 'ghost-btn small', onclick: () => copySession(id) }, 'Copy ID'),
            el('button', { class: 'ghost-btn small', onclick: () => continueInPrompt(id) }, 'Continue in Prompt Center'),
            el('button', { class: 'danger small', onclick: () => closeSession(id) }, 'Close')));
        detail.appendChild(head);
        const msgs = el('div', { class: 'chat-messages', style: 'max-height:60vh' });
        for (const m of data.messages || []) {
          msgs.appendChild(renderMessage(m));
        }
        if (!(data.messages || []).length) msgs.appendChild(el('div', { class: 'empty' }, 'No messages recorded.'));
        detail.appendChild(msgs);
        msgs.scrollTop = msgs.scrollHeight;
      } catch (e) {
        detail.innerHTML = '';
        detail.appendChild(el('div', { class: 'empty' }, e.message));
      }
    }

    // expose for app.js WS events
    state.openSessionDetail = openSessionDetail;
    renderList();
  }

  function renderMessage(m) {
    const role = m.role || 'agent';
    const cls = role === 'user' ? 'user' : role === 'thought' ? 'thought' : role === 'tool' ? 'tool' : role === 'system' || role === 'notice' ? 'system' : 'agent';
    const bubble = el('div', { class: 'bubble' },
      cls === 'tool' || cls === 'system' ? esc(m.content) : Md.render(m.content));
    return el('div', { class: `msg ${cls}`, 'data-msg-id': m.id || '' },
      bubble,
      el('div', { class: 'meta' }, `${role} · ${fmtTime(m.created_at)}`));
  }

  async function copySession(id) {
    try { await navigator.clipboard.writeText(id); toast('Session ID copied', 'ok'); }
    catch { toast(id, ''); }
  }
  function continueInPrompt(id) { Pages.openSession(id); location.hash = '#/prompt'; }
  async function closeSession(id) {
    if (!await confirmDialog('Close this session? The conversation remains in history but the agent session ends.', { danger: true, confirmLabel: 'Close' })) return;
    try { await Api.post(`/api/sessions/${id}/close`); toast('Session closed', 'ok'); App.navigate('conversations'); }
    catch (e) { toast(e.message, 'err'); }
  }

  // ==================== Prompt Center ====================
  async function prompt(container, actions) {
    await refreshWorkspaces();
    const ws = defaultWorkspace();
    state.wsId = ws ? ws.id : null;

    const sessionSel = el('select', { id: 'pc-session' });
    const wsSel = el('select', { id: 'pc-ws', onchange: async () => {
      state.wsId = Number(wsSel.value);
      await loadSessionOptions();
    } },
      ...state.workspaces.map(w => el('option', { value: w.id, selected: ws && w.id === ws.id }, w.name)));
    if (!state.workspaces.length) {
      container.appendChild(el('div', { class: 'panel' }, el('div', { class: 'empty' },
        'No workspaces registered. Add one under Devin Instances first.')));
      return;
    }

    const head = el('div', { class: 'form-row', style: 'margin-bottom:14px;align-items:end' },
      el('div', {}, el('label', { style: 'margin:0' }, 'Workspace'), wsSel),
      el('div', { style: 'flex:2' }, el('label', { style: 'margin:0' }, 'Session'), sessionSel),
      el('div', {}, el('button', { class: 'ghost-btn', onclick: newSession }, 'New session'),));
    container.appendChild(head);

    const chat = el('div', { class: 'panel chat-wrap' });
    const msgs = el('div', { class: 'chat-messages' });
    chat.appendChild(msgs);
    const ta = el('textarea', { id: 'pc-input', placeholder: 'Type a prompt… (⌘/Ctrl+Enter to send)', onkeydown: (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') { e.preventDefault(); send(); }
    }});
    const sendBtn = el('button', { class: 'primary', onclick: send }, 'Send');
    const cancelBtn = el('button', { class: 'danger', onclick: cancelTurn, disabled: true }, 'Cancel');
    chat.appendChild(el('div', { class: 'chat-input' },
      ta,
      el('div', { class: 'actions' }, sendBtn, cancelBtn)));
    container.appendChild(chat);

    async function loadSessionOptions() {
      sessionSel.innerHTML = '';
      sessionSel.appendChild(el('option', { value: '' }, '+ New conversation'));
      try {
        const data = await Api.get(`/api/workspaces/${state.wsId}/sessions`);
        for (const s of (data.sessions || [])) {
          const row = s.row || s;
          sessionSel.appendChild(el('option', { value: row.id }, `${row.title || row.id} (${row.source || 'cli'})`));
        }
      } catch (e) { /* devin may be unavailable */ }
      if (state.currentSessionId) sessionSel.value = state.currentSessionId;
    }

    async function ensureSession() {
      const existing = sessionSel.value;
      if (existing) {
        state.currentSessionId = existing;
        // Load history if not already shown.
        const data = await Api.get(`/api/sessions/${existing}`).catch(() => null);
        if (data && data.messages) {
          msgs.innerHTML = '';
          for (const m of data.messages) msgs.appendChild(renderMessage(m));
          msgs.scrollTop = msgs.scrollHeight;
        }
        return existing;
      }
      // Create new ACP session.
      const res = await Api.post('/api/sessions', { workspace_id: state.wsId });
      state.currentSessionId = res.session.id;
      await loadSessionOptions();
      sessionSel.value = state.currentSessionId;
      msgs.innerHTML = '';
      return state.currentSessionId;
    }

    async function newSession() {
      sessionSel.value = '';
      state.currentSessionId = null;
      msgs.innerHTML = '';
      msgs.appendChild(el('div', { class: 'empty' }, 'New conversation — type a prompt below to start.'));
    }

    async function send() {
      const text = ta.value.trim();
      if (!text) return;
      try {
        const sid = await ensureSession();
        // Optimistically render user message.
        msgs.appendChild(el('div', { class: 'msg user' },
          el('div', { class: 'bubble' }, esc(text)),
          el('div', { class: 'meta' }, 'you · just now')));
        msgs.scrollTop = msgs.scrollHeight;
        ta.value = '';
        sendBtn.disabled = true; cancelBtn.disabled = false;
        App.noteSentPrompt(sid, text);
        await Api.post(`/api/sessions/${sid}/prompts`, { text });
      } catch (e) {
        toast(e.message, 'err');
        sendBtn.disabled = false; cancelBtn.disabled = true;
      }
    }

    async function cancelTurn() {
      if (!state.currentSessionId) return;
      try { await Api.post(`/api/sessions/${state.currentSessionId}/cancel`); toast('Cancel requested', 'ok'); }
      catch (e) { toast(e.message, 'err'); }
    }

    // Mark send button state on session updates via WS (handled in app.js hook).
    state.onPromptState = (running) => {
      sendBtn.disabled = running;
      cancelBtn.disabled = !running;
      if (!running) ta.focus();
    };

    await loadSessionOptions();
    msgs.appendChild(el('div', { class: 'empty' },
      state.workspaces.length ? 'Select a session or start a new conversation.' : 'Add a workspace first.'));
  }

  // ==================== MCP ====================
  async function mcp(container, actions) {
    await refreshWorkspaces();
    const wsSel = el('select', { onchange: render },
      el('option', { value: '' }, 'User scope (all projects)'),
      ...state.workspaces.map(w => el('option', { value: w.id }, `${w.name} — project/local`)));
    actions.appendChild(wsSel);
    actions.appendChild(el('button', { class: 'primary', onclick: addMcpDialog }, 'Add server'));
    const wrap = el('div', { class: 'panel' }, el('div', { class: 'panel-body flush' }));
    container.appendChild(wrap);

    async function render() {
      const wsId = wsSel.value ? Number(wsSel.value) : null;
      const params = wsId ? `?workspace_id=${wsId}` : '';
      const data = await Api.get('/api/mcp' + params).catch(e => ({ error: e.message }));
      const body = wrap.querySelector('.panel-body');
      body.innerHTML = '';
      if (data.error) { empty(body, data.error); return; }
      const servers = data.servers || [];
      if (!servers.length) { empty(body, 'No MCP servers configured. Add one to get started.'); return; }
      for (const s of servers) {
        body.appendChild(el('div', { class: 'list-row', style: 'align-items:flex-start' },
          el('div', { class: 'grow' },
            el('div', { style: 'display:flex;gap:8px;align-items:center;flex-wrap:wrap' },
              el('span', { class: 'title mono' }, s.name),
              badge(s.transport, s.transport === 'stdio' ? 'purple' : 'blue'),
              badge(s.scope, ''),
              s.disabled ? badge('disabled', 'red') : badge('enabled', 'green')),
            el('div', { class: 'sub mono', style: 'margin-top:4px' },
              s.transport === 'stdio'
                ? `command: ${(s.config.command || '')} ${(s.config.args || []).join(' ')}`.trim()
                : `url: ${s.config.url || ''}`),
            el('div', { class: 'sub', style: 'margin-top:2px' }, s.source_file)),
          el('div', { style: 'display:flex;gap:6px;flex-wrap:wrap;justify-content:flex-end' },
            el('button', { class: 'ghost-btn small', onclick: () => viewMcp(s) }, 'Details'),
            el('button', { class: 'ghost-btn small', onclick: () => toggleMcp(s) }, s.disabled ? 'Enable' : 'Disable'),
            el('button', { class: 'danger small', onclick: () => removeMcp(s) }, 'Remove'))));
      }
    }

    async function toggleMcp(s) {
      try {
        await Api.patch(`/api/mcp/${encodeURIComponent(s.name)}`, { enabled: s.disabled, scope: s.scope, workspace_id: s.workspace_id });
        toast(`${s.name} ${s.disabled ? 'enabled' : 'disabled'}`, 'ok');
        render();
      } catch (e) { toast(e.message, 'err'); }
    }

    async function removeMcp(s) {
      if (!await confirmDialog(`Remove MCP server "${s.name}" (${s.scope} scope)? This edits Devin's MCP config.`, { danger: true, confirmLabel: 'Remove' })) return;
      try {
        await Api.del(`/api/mcp/${encodeURIComponent(s.name)}?scope=${s.scope}${s.workspace_id ? `&workspace_id=${s.workspace_id}` : ''}`);
        toast('Server removed', 'ok'); render();
      } catch (e) { toast(e.message, 'err'); }
    }

    function viewMcp(s) {
      const pre = el('pre', { class: 'mono', style: 'background:var(--bg);padding:12px;border-radius:6px;overflow-x:auto;font-size:11.5px' }, JSON.stringify(s.config, null, 2));
      const body = el('div', {},
        el('p', { class: 'muted' }, `${s.name} — ${s.scope} scope — ${s.source_file}`),
        el('p', { class: 'muted' }, 'Secrets are redacted. Connection status is managed by Devin CLI at session runtime.'),
        pre);
      const btns = [];
      if (s.transport !== 'stdio') {
        btns.push(el('button', { class: 'ghost-btn', onclick: async () => {
          try { const r = await Api.post(`/api/mcp/${encodeURIComponent(s.name)}/login?workspace_id=${s.workspace_id || ''}`); toast('Login flow output: ' + (r.output || '').slice(0, 200), 'ok'); }
          catch (e) { toast(e.message, 'err'); }
        } }, 'OAuth login'));
        btns.push(el('button', { class: 'ghost-btn', onclick: async () => {
          try { await Api.post(`/api/mcp/${encodeURIComponent(s.name)}/logout?workspace_id=${s.workspace_id || ''}`); toast('Logged out', 'ok'); }
          catch (e) { toast(e.message, 'err'); }
        } }, 'OAuth logout'));
      }
      modal('MCP server — ' + s.name, body, btns);
    }

    function addMcpDialog() {
      const wsId = wsSel.value ? Number(wsSel.value) : null;
      const scopeSel = el('select', {},
        el('option', { value: wsId ? 'local' : 'user', selected: true }, wsId ? 'local (gitignored, this project)' : 'user (global)'),
        ...(wsId ? [el('option', { value: 'project' }, 'project (committed)')] : []));
      const transportSel = el('select', { onchange: (e) => {
        urlWrap.style.display = e.target.value === 'stdio' ? 'none' : 'block';
        cmdWrap.style.display = e.target.value === 'stdio' ? 'block' : 'none';
      } }, el('option', { value: 'stdio' }, 'stdio (local command)'), el('option', { value: 'http' }, 'http (remote)'), el('option', { value: 'sse' }, 'sse (legacy remote)'));
      const nameI = el('input', { placeholder: 'server-name' });
      const urlI = el('input', { placeholder: 'https://mcp.example.com/mcp' });
      const cmdI = el('input', { placeholder: 'npx' });
      const argsI = el('input', { placeholder: '-y @company/mcp-server --port 3000' });
      const envI = el('textarea', { placeholder: 'KEY=VALUE per line (optional)', style: 'min-height:60px' });
      const hdrI = el('textarea', { placeholder: 'Header-Name: value per line (optional)', style: 'min-height:60px' });
      const urlWrap = el('div', { style: 'display:none' }, el('label', {}, 'Server URL', urlI));
      const cmdWrap = el('div', {}, el('label', {}, 'Command', cmdI), el('label', {}, 'Arguments (space-separated)', argsI), el('label', {}, 'Environment variables', envI));
      modal('Add MCP server', el('div', {},
        el('label', {}, 'Scope', scopeSel),
        el('label', {}, 'Transport', transportSel),
        el('label', {}, 'Name', nameI),
        urlWrap, cmdWrap,
        el('label', {}, 'Headers (http only)', hdrI)), [
        el('button', { class: 'ghost-btn', onclick: (e) => e.target.closest('.modal-backdrop').remove() }, 'Cancel'),
        el('button', { class: 'primary', onclick: async () => {
          const name = nameI.value.trim();
          if (!name) return toast('Name required', 'err');
          const transport = transportSel.value;
          const kv = (txt) => {
            const o = {};
            for (const line of txt.split('\n')) {
              const i = line.indexOf('=');
              const hi = line.indexOf(':');
              if (transport !== 'stdio' && hi > 0) o[line.slice(0, hi).trim()] = line.slice(hi + 1).trim();
              else if (i > 0) o[line.slice(0, i).trim()] = line.slice(i + 1).trim();
            }
            return o;
          };
          const body = {
            workspace_id: wsId, scope: scopeSel.value, name, transport,
            url: transport === 'stdio' ? null : urlI.value.trim(),
            command: transport === 'stdio' ? cmdI.value.trim() : null,
            args: transport === 'stdio' ? argsI.value.trim().split(/\s+/).filter(Boolean) : [],
            env: transport === 'stdio' ? kv(envI.value) : {},
            headers: transport !== 'stdio' ? kv(hdrI.value) : {},
          };
          try {
            await Api.post('/api/mcp', body);
            document.getElementById('modal-root').innerHTML = '';
            toast('Server added — Devin CLI config updated', 'ok');
            render();
          } catch (e) { toast(e.message, 'err'); }
        } }, 'Add'),
      ]);
    }
    render();
  }

  // ==================== Configuration ====================
  async function configPage(container, actions) {
    await refreshWorkspaces();
    const scopeSel = el('select', { id: 'cfg-scope', onchange: load },
      el('option', { value: 'user' }, 'User config (~/.config/devin/config.json)'),
      el('option', { value: 'project' }, 'Project config (.devin/config.json)'),
      el('option', { value: 'local' }, 'Local overrides (.devin/config.local.json)'));
    const wsSel = el('select', { id: 'cfg-ws', style: 'max-width:200px', onchange: load },
      ...state.workspaces.map((w, i) => el('option', { value: w.id, selected: i === 0 }, w.name)));
    actions.appendChild(scopeSel);
    actions.appendChild(wsSel);
    actions.appendChild(el('button', { class: 'ghost-btn', onclick: showBackups }, 'Backups'));
    actions.appendChild(el('button', { class: 'primary', id: 'cfg-save', onclick: save }, 'Save'));

    const meta = el('div', { class: 'muted mono', style: 'margin-bottom:10px' });
    const ta = el('textarea', { id: 'cfg-editor', spellcheck: 'false', style: 'min-height:55vh;font-size:12.5px' });
    container.appendChild(meta);
    container.appendChild(ta);

    let currentMtime = null;
    async function load() {
      const scope = scopeSel.value;
      const needsWs = scope !== 'user';
      wsSel.style.display = needsWs ? '' : 'none';
      const wsId = needsWs && wsSel.value ? Number(wsSel.value) : null;
      if (needsWs && !wsId) { meta.textContent = 'Select a workspace.'; return; }
      meta.textContent = 'Loading…';
      try {
        const d = await Api.get(`/api/config?scope=${scope}${wsId ? `&workspace_id=${wsId}` : ''}`);
        const c = d.config;
        ta.value = c.content || '{}';
        currentMtime = c.mtime;
        meta.textContent = `${c.path}${c.exists ? '' : ' (does not exist yet)'} · mtime ${c.mtime ?? 'n/a'} · ${c.valid_json ? 'valid JSON' : 'INVALID JSON'}`;
      } catch (e) {
        meta.textContent = e.message;
      }
    }

    async function save() {
      const scope = scopeSel.value;
      const needsWs = scope !== 'user';
      const wsId = needsWs && wsSel.value ? Number(wsSel.value) : null;
      try {
        const d = await Api.put('/api/config', { scope, workspace_id: wsId, content: ta.value, expected_mtime: currentMtime });
        const c = d.config;
        currentMtime = c.mtime;
        meta.textContent = `Saved. ${c.path} · ${c.valid_json ? 'valid JSON' : 'INVALID JSON'}`;
        toast('Config saved (backup created)', 'ok');
      } catch (e) { toast(e.message, 'err'); }
    }

    async function showBackups() {
      const d = await Api.get('/api/config/backups').catch(() => ({ backups: [] }));
      const body = el('div', {}, el('p', { class: 'muted' }, 'Automatic backups created before each config write.'));
      const list = el('div', { class: 'panel-body flush' });
      for (const b of (d.backups || []).slice(0, 50)) {
        list.appendChild(el('div', { class: 'list-row' },
          el('div', { class: 'grow mono', style: 'font-size:12px' }, b.name),
          el('div', { class: 'sub' }, `${(b.size / 1024).toFixed(1)} KB · ${timeAgo(new Date(b.modified).toISOString())}`),
          el('button', { class: 'ghost-btn small', onclick: async () => {
            const r = await Api.get(`/api/config/backups/${encodeURIComponent(b.name)}`);
            ta.value = r.content;
            document.getElementById('modal-root').innerHTML = '';
            toast('Backup content loaded into editor — review then Save', 'ok');
          } }, 'Load')));
      }
      if (!(d.backups || []).length) empty(list, 'No backups yet.');
      body.appendChild(list);
      modal('Config backups', body);
    }
    load();
  }

  // ==================== Security ====================
  async function security(container, actions) {
    const [devices, audit] = await Promise.all([
      Api.get('/api/devices'), Api.get('/api/audit?limit=100'),
    ]);
    // Password change
    const pwCard = el('div', { class: 'card', style: 'margin-bottom:18px' },
      el('h2', {}, 'Change password'),
      el('form', { onsubmit: async (e) => {
        e.preventDefault();
        const f = e.target;
        try {
          await Api.post('/api/auth/change-password', {
            current_password: f.current_password.value,
            new_password: f.new_password.value,
          });
          toast('Password changed — other sessions revoked', 'ok');
          f.reset();
        } catch (err) { toast(err.message, 'err'); }
      } },
        el('label', {}, 'Current password', el('input', { name: 'current_password', type: 'password', required: true })),
        el('div', { class: 'form-row' },
          el('label', {}, 'New password', el('input', { name: 'new_password', type: 'password', required: true, minlength: 10 })),
          el('label', {}, 'Confirm', el('input', { name: 'confirm', type: 'password', required: true, minlength: 10 }))),
        el('button', { class: 'primary', type: 'submit' }, 'Change password')));
    container.appendChild(pwCard);

    // Devices
    const devPanel = el('div', { class: 'panel', style: 'margin-bottom:18px' },
      el('div', { class: 'panel-head' }, el('h2', {}, 'Devices & sessions'), el('span', { class: 'muted' }, 'each login creates a revocable session')),
      el('div', { class: 'panel-body flush' }));
    const db = devPanel.querySelector('.panel-body');
    const devs = devices.devices || [];
    if (!devs.length) empty(db, 'No devices recorded yet.');
    for (const d of devs.slice(0, 50)) {
      db.appendChild(el('div', { class: 'list-row' },
        el('div', { class: 'grow' },
          el('div', { class: 'title' }, d.name),
          el('div', { class: 'sub mono' }, `${d.ip || 'unknown ip'} · seen ${timeAgo(d.last_seen_at)} · created ${timeAgo(d.created_at)}`)),
        d.revoked_at ? badge('revoked', 'red') : el('button', { class: 'danger small', onclick: async () => {
          if (!await confirmDialog(`Revoke "${d.name}"? Its active sessions will be logged out.`, { danger: true, confirmLabel: 'Revoke' })) return;
          try { await Api.post(`/api/devices/${d.id}/revoke`); toast('Device revoked', 'ok'); App.navigate('security'); }
          catch (e) { toast(e.message, 'err'); }
        } }, 'Revoke')));
    }
    container.appendChild(devPanel);

    // Audit log
    const auPanel = el('div', { class: 'panel' },
      el('div', { class: 'panel-head' }, el('h2', {}, 'Access log (audit)'), el('span', { class: 'muted' }, `${(audit.entries || []).length} entries`)),
      el('div', { class: 'panel-body flush' }));
    const ab = auPanel.querySelector('.panel-body');
    for (const e of (audit.entries || []).slice(0, 100)) {
      ab.appendChild(el('div', { class: 'list-row' },
        el('div', { class: 'grow' },
          el('div', { class: 'title mono', style: 'font-size:12.5px' }, `${e.actor} → ${e.action}`),
          el('div', { class: 'sub' }, `${fmtTime(e.ts)}${e.ip ? ' · ' + e.ip : ''}${e.detail ? ' · ' + String(e.detail).slice(0, 100) : ''}`))));
    }
    if (!(audit.entries || []).length) empty(ab, 'No audit entries.');
    container.appendChild(auPanel);
  }

  // ==================== Settings ====================
  async function settingsPage(container, actions) {
    const [st, status] = await Promise.all([Api.get('/api/settings'), Api.get('/api/status')]);
    const devin = status.devin || {};
    const sys = el('div', { class: 'grid cols-3', style: 'margin-bottom:18px' },
      stat('Version', st.version, ''),
      stat('Bind', `${st.host}:${st.port}`, st.data_dir, 'mono'),
      stat('Devin CLI', devin.installed ? (devin.version || 'found') : 'not found', devin.binary_path || '', 'mono'));
    function stat(l, v, s, cls='') { return el('div', { class: 'stat' }, el('div', { class: 'label' }, l), el('div', { class: `value ${cls}`, style: 'font-size:17px' }, String(v)), s ? el('div', { class: 'sub mono' }, String(s)) : null); }
    container.appendChild(sys);

    const form = el('div', { class: 'card' },
      el('h2', {}, 'Server settings'),
      el('p', { class: 'muted' }, 'Changes persist to the Remote-Control config file and require a restart to take effect.'));
    const hostI = el('input', { value: st.host });
    const portI = el('input', { type: 'number', value: st.port, min: 1, max: 65535 });
    const devinI = el('input', { value: st.devin_binary || '', placeholder: 'auto-detect (e.g. /opt/homebrew/bin/devin)' });
    const argsI = el('input', { value: (st.devin_args || []).join(' '), placeholder: 'extra args for devin acp' });
    const rootsI = el('textarea', { value: (st.workspace_roots || []).join('\n'), placeholder: 'optional: one directory per line to scan for workspaces', style: 'min-height:70px' });
    const idleI = el('input', { type: 'number', value: st.acp_idle_timeout_minutes, min: 1 });
    form.append(
      el('label', {}, 'Bind host', hostI,
        el('span', { class: 'muted', style: 'font-size:11.5px' }, 'Use 127.0.0.1 for local-only. 0.0.0.0 exposes on LAN — always use HTTPS (e.g. Tailscale) for remote access.')),
      el('label', {}, 'Port', portI),
      el('label', {}, 'Devin CLI path', devinI,
        el('span', { class: 'muted', style: 'font-size:11.5px' }, `Detected: ${st.devin_binary_detected || 'none'}`)),
      el('label', {}, 'Devin ACP extra args', argsI),
      el('label', {}, 'Workspace scan roots', rootsI),
      el('label', {}, 'ACP idle timeout (minutes)', idleI),
      el('div', { style: 'display:flex;gap:8px' },
        el('button', { class: 'primary', onclick: async () => {
          try {
            await Api.put('/api/settings', {
              host: hostI.value.trim(), port: Number(portI.value),
              devin_binary: devinI.value.trim(),
              devin_args: argsI.value.trim() ? argsI.value.trim().split(/\s+/) : [],
              workspace_roots: rootsI.value.split('\n').map(s => s.trim()).filter(Boolean),
              acp_idle_timeout_minutes: Number(idleI.value),
            });
            toast('Settings saved — restart the server to apply', 'ok');
          } catch (e) { toast(e.message, 'err'); }
        } }, 'Save settings')));
    container.appendChild(form);
  }

  // openSession helper used by overview/prompt
  function openSession(id) {
    state.currentSessionId = id;
  }

  const titles = {
    overview: 'Overview', instances: 'Devin Instances', conversations: 'Conversations',
    prompt: 'Prompt Center', mcp: 'MCP Management', config: 'Configuration',
    security: 'Security', settings: 'Settings',
  };

  return {
    state, refreshWorkspaces, defaultWorkspace, openSession,
    pages: {
      overview, instances, conversations, prompt, mcp,
      config: configPage, security, settings: settingsPage,
    },
    titles, renderMessage, statusBadge,
  };
})();
