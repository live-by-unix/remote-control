/* Minimal safe Markdown renderer: escapes all HTML first, then applies
   a small markdown subset. No raw HTML is ever injected. */
const Md = (() => {
  function escapeHtml(s) {
    return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
            .replace(/"/g, '&quot;').replace(/'/g, '&#39;');
  }

  function inline(s) {
    // code spans first
    s = s.replace(/`([^`\n]+)`/g, (_, c) => `<code>${escapeHtml(c)}</code>`);
    // bold / italic
    s = s.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    s = s.replace(/(^|[^*])\*([^*\n]+)\*/g, '$1<em>$2</em>');
    // links [text](url) — only http(s)
    s = s.replace(/\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)/g,
      (_, t, u) => `<a href="${escapeHtml(u)}" target="_blank" rel="noopener noreferrer">${t}</a>`);
    return s;
  }

  function render(src) {
    if (!src) return '';
    const lines = String(src).replace(/\r\n/g, '\n').split('\n');
    let html = '';
    let inCode = false, codeBuf = [], inList = null, inTable = false, tableBuf = [];

    const flushList = () => {
      if (inList) { html += `</${inList}>`; inList = null; }
    };
    const flushTable = () => {
      if (!inTable) return;
      const rows = tableBuf;
      let t = '<table>';
      rows.forEach((r, i) => {
        const cells = r.split('|').map(c => c.trim()).filter((_, j, a) => !(j === 0 && a.length > 1 && c === '') || true);
        // strip leading/trailing empties from split
        const parts = r.trim().replace(/^\|/, '').replace(/\|$/, '').split('|').map(c => c.trim());
        if (i === 1 && parts.every(p => /^:?-{2,}:?$/.test(p))) return; // separator
        const tag = i === 0 ? 'th' : 'td';
        t += '<tr>' + parts.map(p => `<${tag}>${inline(escapeHtml(p))}</${tag}>`).join('') + '</tr>';
      });
      t += '</table>';
      html += t;
      inTable = false; tableBuf = [];
    };

    for (const raw of lines) {
      const line = raw;
      if (line.trim().startsWith('```')) {
        flushList(); flushTable();
        if (inCode) {
          html += `<pre><code>${escapeHtml(codeBuf.join('\n'))}</code></pre>`;
          codeBuf = []; inCode = false;
        } else { inCode = true; }
        continue;
      }
      if (inCode) { codeBuf.push(line); continue; }

      if (/^\s*\|.*\|\s*$/.test(line) && line.includes('|')) {
        flushList(); inTable = true; tableBuf.push(line); continue;
      } else if (inTable) { flushTable(); }

      const h = line.match(/^(#{1,4})\s+(.*)/);
      if (h) { flushList(); html += `<h${h[1].length}>${inline(escapeHtml(h[2]))}</h${h[1].length}>`; continue; }

      if (/^\s*[-*]\s+/.test(line)) {
        if (inList !== 'ul') { flushList(); html += '<ul>'; inList = 'ul'; }
        html += `<li>${inline(escapeHtml(line.replace(/^\s*[-*]\s+/, '')))}</li>`;
        continue;
      }
      if (/^\s*\d+[.)]\s+/.test(line)) {
        if (inList !== 'ol') { flushList(); html += '<ol>'; inList = 'ol'; }
        html += `<li>${inline(escapeHtml(line.replace(/^\s*\d+[.)]\s+/, '')))}</li>`;
        continue;
      }
      flushList();

      if (/^>\s?/.test(line)) {
        html += `<blockquote>${inline(escapeHtml(line.replace(/^>\s?/, '')))}</blockquote>`;
        continue;
      }
      if (line.trim() === '') { html += '<br>'; continue; }
      html += `<p>${inline(escapeHtml(line))}</p>`;
    }
    if (inCode) html += `<pre><code>${escapeHtml(codeBuf.join('\n'))}</code></pre>`;
    flushList(); flushTable();
    return html;
  }

  return { render, escapeHtml };
})();
