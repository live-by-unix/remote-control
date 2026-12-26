/* WebSocket client: connects to /ws with cookie auth, dispatches events. */
const WS = (() => {
  let socket = null;
  let retryMs = 1000;
  const listeners = new Set();

  function onEvent(fn) { listeners.add(fn); return () => listeners.delete(fn); }

  function setStatus(state, label) {
    const el = document.getElementById('conn-status');
    const lbl = document.getElementById('conn-label');
    if (el) { el.className = 'conn ' + state; }
    if (lbl) lbl.textContent = label;
  }

  function connect() {
    if (socket && (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING)) return;
    const proto = location.protocol === 'https:' ? 'wss' : 'ws';
    socket = new WebSocket(`${proto}://${location.host}/ws`);
    setStatus('wait', 'connecting…');
    socket.onopen = () => { retryMs = 1000; setStatus('ok', 'live'); };
    socket.onclose = () => {
      setStatus('bad', 'disconnected');
      socket = null;
      setTimeout(connect, Math.min(retryMs, 15000));
      retryMs = Math.min(retryMs * 2, 15000);
    };
    socket.onerror = () => { try { socket.close(); } catch {} };
    socket.onmessage = (e) => {
      let data;
      try { data = JSON.parse(e.data); } catch { return; }
      for (const fn of listeners) { try { fn(data); } catch {} }
    };
  }

  function disconnect() {
    if (socket) { socket.close(); socket = null; }
    setStatus('bad', 'offline');
  }

  return { connect, disconnect, onEvent };
})();
