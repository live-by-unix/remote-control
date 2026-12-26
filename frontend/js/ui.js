/* UI helpers: toast, modal, formatting, element builder. */
const UI = (() => {
  function el(tag, attrs = {}, ...children) {
    const e = document.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) {
      if (k === 'class') e.className = v;
      else if (k === 'html') e.innerHTML = v;
      else if (k.startsWith('on') && typeof v === 'function') e.addEventListener(k.slice(2), v);
      else if (v !== null && v !== undefined && v !== false) e.setAttribute(k, v === true ? '' : v);
    }
    for (const c of children.flat()) {
      if (c == null) continue;
      e.appendChild(typeof c === 'string' ? document.createTextNode(c) : c);
    }
    return e;
  }

  function toast(msg, kind = '') {
    const root = document.getElementById('toast-root');
    const t = el('div', { class: `toast ${kind}` }, msg);
    root.appendChild(t);
    setTimeout(() => t.remove(), kind === 'err' ? 6000 : 3500);
  }

  function esc(s) { return Md.escapeHtml(String(s ?? '')); }

  function timeAgo(iso) {
    if (!iso) return '';
    const t = new Date(iso);
    if (isNaN(t)) return iso;
    const diff = (Date.now() - t.getTime()) / 1000;
    if (diff < 60) return 'just now';
    if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
    if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
    if (diff < 86400 * 30) return `${Math.floor(diff / 86400)}d ago`;
    return t.toLocaleDateString();
  }
  function fmtTime(iso) {
    if (!iso) return '';
    const t = new Date(iso);
    return isNaN(t) ? iso : t.toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  }

  function badge(text, kind = '') { return el('span', { class: `badge ${kind}` }, text); }

  function modal(title, bodyNode, footerNodes = []) {
    const root = document.getElementById('modal-root');
    const close = () => { root.innerHTML = ''; };
    const backdrop = el('div', { class: 'modal-backdrop', onclick: (e) => { if (e.target === backdrop) close(); } },
      el('div', { class: 'modal' },
        el('div', { style: 'display:flex;justify-content:space-between;align-items:center;margin-bottom:14px' },
          el('h2', {}, title),
          el('button', { class: 'ghost-btn small', onclick: close }, '✕')),
        bodyNode,
        footerNodes.length ? el('div', { style: 'display:flex;gap:8px;justify-content:flex-end;margin-top:16px' }, ...footerNodes) : null));
    root.innerHTML = '';
    root.appendChild(backdrop);
    return { close };
  }

  function confirmDialog(message, { danger = false, confirmLabel = 'Confirm' } = {}) {
    return new Promise((resolve) => {
      const done = (v) => { m.close(); resolve(v); };
      const m = modal('Confirm', el('p', {}, message), [
        el('button', { class: 'ghost-btn', onclick: () => done(false) }, 'Cancel'),
        el('button', { class: danger ? 'danger' : 'primary', onclick: () => done(true) }, confirmLabel),
      ]);
    });
  }

  function loading(container) {
    if (!container) return;
    container.innerHTML = '';
    container.appendChild(el('div', { class: 'empty' }, 'Loading…'));
  }
  function empty(container, msg = 'Nothing here yet.') {
    if (!container) return;
    container.innerHTML = '';
    container.appendChild(el('div', { class: 'empty' }, msg));
  }

  return { el, toast, esc, timeAgo, fmtTime, badge, modal, confirmDialog, loading, empty };
})();
