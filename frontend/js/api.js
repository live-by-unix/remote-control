/* API client: cookie auth + CSRF header + JSON helpers. */
const Api = (() => {
  let csrfToken = null;
  let username = null;

  function setSession(data) {
    csrfToken = data.csrf_token || null;
    username = data.username || null;
  }
  function clearSession() { csrfToken = null; username = null; }
  function getUsername() { return username; }

  async function request(method, path, body) {
    const headers = { 'Accept': 'application/json' };
    if (body !== undefined) headers['Content-Type'] = 'application/json';
    if (method !== 'GET' && csrfToken) headers['X-CSRF-Token'] = csrfToken;
    const res = await fetch(path, {
      method,
      headers,
      credentials: 'same-origin',
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    if (res.status === 401) {
      clearSession();
      window.dispatchEvent(new CustomEvent('rc:unauthorized'));
      throw new ApiError('authentication required', 401);
    }
    if (res.status === 428) {
      window.dispatchEvent(new CustomEvent('rc:setup-required'));
      throw new ApiError('setup required', 428);
    }
    let data = null;
    const text = await res.text();
    if (text) {
      try { data = JSON.parse(text); } catch { data = text; }
    }
    if (!res.ok) {
      const msg = (data && data.error) || `HTTP ${res.status}`;
      throw new ApiError(msg, res.status, data);
    }
    return data;
  }

  class ApiError extends Error {
    constructor(message, status, data) {
      super(message);
      this.status = status;
      this.data = data;
    }
  }

  return {
    get: (p) => request('GET', p),
    post: (p, b) => request('POST', p, b ?? {}),
    put: (p, b) => request('PUT', p, b ?? {}),
    patch: (p, b) => request('PATCH', p, b ?? {}),
    del: (p) => request('DELETE', p),
    setSession, clearSession, getUsername, ApiError,
  };
})();
