/* Atlas Commerce — offline shell, shared UI assets, background sync
 * v9: printable HTML reports / print tabs must never be rewritten as JSON
 */
/* v10 — shell/navigations bypass the HTTP cache entirely: after a deploy the
 * next activation serves the fresh index.html immediately (stale HTTP-cache
 * copies of index.html used to survive deploys and re-poison the precache). */
const CACHE_SHELL = 'atlas-shell-v12';
const CACHE_ASSETS = 'atlas-assets-v12';
const MAX_ASSETS = 256;
const SHELL = ['/', '/index.html', '/manifest.webmanifest', '/favicon.svg', '/logo.svg', '/logo-mark.svg'];
const OUTBOX_TAG = 'atlas-outbox-sync';

self.addEventListener('install', (event) => {
  event.waitUntil(
    caches.open(CACHE_SHELL).then((c) => c.addAll(SHELL.map((p) => new Request(p, { cache: 'no-store' }))).catch(() => {})).then(() => self.skipWaiting())
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches.keys().then((keys) =>
      Promise.all(
        keys
          .filter((k) => /^atlas-(?:shell|api|assets)-v\d+$/.test(k) && k !== CACHE_SHELL && k !== CACHE_ASSETS)
          .map((k) => caches.delete(k))
      )
    ).then(() => self.clients.claim())
  );
});

function isApiGet(url) {
  return (
    url.origin === self.location.origin &&
    url.pathname.startsWith('/api/') &&
    !url.pathname.includes('/auth/')
  );
}

function isJsonResponse(res) {
  if (!res || !res.ok) return false;
  const ct = (res.headers.get('content-type') || '').toLowerCase();
  return ct.includes('application/json');
}

/** HTML documents opened in a tab or fetched for print — not JSON APIs. */
function isHtmlDocumentApi(url, req) {
  if (req.mode === 'navigate' || req.destination === 'document') return true;
  const p = url.pathname;
  if (p.startsWith('/api/reports/')) {
    if (p.endsWith('.csv')) return false;
    if (/\/(aging|tva|cogs)\/?$/.test(p)) return false;
    return true;
  }
  if (/^\/api\/(invoices|bills|receipts)\/\d+\/(print|pdf|ubl)(\.xml)?$/.test(p)) return true;
  if (/^\/api\/print\/thermal\/\d+$/.test(p)) return true;
  if (/^\/api\/(delivery-notes\/\d+\/print|employees\/(\d+\/)?form\/print)$/.test(p)) return true;
  if (p === '/api/settings/invoice-preview') return true;
  const accept = (req.headers.get('Accept') || '').toLowerCase();
  if (accept.includes('text/html') && !accept.includes('application/json')) return true;
  return false;
}

async function putCache(cacheName, request, response) {
  if (!response || !response.ok) return;
  try {
    const cache = await caches.open(cacheName);
    await cache.put(request, response.clone());
  } catch {
    /* ignore */
  }
}

async function readCachedShell() {
  try {
    const cache = await caches.open(CACHE_SHELL);
    return (await cache.match('/')) || (await cache.match('/index.html')) || null;
  } catch { return null; }
}

function safeNavigationShell(response) {
  if (!response || !response.ok || response.redirected || !response.url) return false;
  try {
    if (new URL(response.url).origin !== self.location.origin) return false;
  } catch { return false; }
  const policy = (response.headers.get('cache-control') || '').toLowerCase();
  return (response.headers.get('content-type') || '').toLowerCase().includes('text/html') && !/\b(?:private|no-store)\b/.test(policy);
}

self.addEventListener('fetch', (event) => {
  const req = event.request;
  if (req.method !== 'GET') return;

  let url;
  try {
    url = new URL(req.url);
  } catch {
    return;
  }

  if (isApiGet(url)) {
    if (isHtmlDocumentApi(url, req)) {
      event.respondWith(
        fetch(req).catch(
          () =>
            new Response(
              '<!DOCTYPE html><html lang="fr"><body style="font-family:system-ui;padding:40px"><p>Hors ligne — impossible d’ouvrir le document.</p></body></html>',
              { status: 503, headers: { 'Content-Type': 'text/html; charset=utf-8' } },
            ),
        ),
      );
      return;
    }

    event.respondWith(
      (async () => {
        try {
          const res = await fetch(req);
          if (isJsonResponse(res)) return res;
          const text = await res.clone().text().catch(() => '');
          if (/<!DOCTYPE|<html/i.test(text)) {
            return new Response(
              JSON.stringify({
                success: false,
                error:
                  "L'API a renvoyé une page HTML au lieu de JSON (route Worker manquante ou timeout). Rechargez après déploiement.",
                code: 'API_RETURNED_HTML',
              }),
              { status: 502, headers: { 'Content-Type': 'application/json' } }
            );
          }
          return res;
        } catch {
          // API responses may contain private account data. Never use the
          // origin-wide Cache Storage as a cross-session offline API cache.
          return new Response(
            JSON.stringify({ success: false, error: 'Hors ligne', offline: true, code: 'OFFLINE' }),
            { status: 503, headers: { 'Content-Type': 'application/json' } }
          );
        }
      })()
    );
    return;
  }

  // Authentication endpoints bypass the asset cache regardless of their suffix.
  if (url.origin !== self.location.origin || url.pathname.startsWith('/api/')) return;

  // Vite's content-hashed JS/CSS bundles are immutable. Reuse them without a
  // background network request; the next HTML document points at new hashes.
  // Other resources keep the existing revalidation strategy below.
  if (/^\/assets\/[^/]+-[A-Za-z0-9_-]{8}\.(?:js|css)$/.test(url.pathname) && !url.search) {
    const result = (async () => {
      const cache = await caches.open(CACHE_ASSETS).catch(() => null);
      if (cache && !['no-store', 'reload', 'no-cache'].includes(req.cache)) {
        const hit = await cache.match(req).catch(() => undefined);
        if (hit) return { response: hit };
      }
      try {
        const response = await fetch(req);
        const type = (response.headers.get('content-type') || '').toLowerCase();
        const expected = url.pathname.endsWith('.css') ? type.includes('text/css') : /(?:javascript|ecmascript)/.test(type);
        const policy = (response.headers.get('cache-control') || '').toLowerCase();
        const write = cache && response.ok && expected && !/\b(?:no-store|private|no-cache)\b/.test(policy) && req.cache !== 'no-store'
          ? cache.put(req, response.clone()).then(async () => {
              const keys = await cache.keys();
              await Promise.all(keys.slice(0, Math.max(0, keys.length - MAX_ASSETS)).map((key) => cache.delete(key)));
            }).catch(() => {}) : undefined;
        return { response, write };
      } catch {
        return { response: new Response('', { status: 504 }) };
      }
    })();
    event.respondWith(result.then((value) => value.response));
    event.waitUntil(result.then((value) => value.write));
    return;
  }

  if (url.pathname.startsWith('/assets/') || /\.(js|css|svg|png|woff2?)$/.test(url.pathname)) {
    event.respondWith(
      (async () => {
        // Match the same cache used for revalidation writes; other apps on
        // this origin must not supply our static assets.
        const cache = await caches.open(CACHE_SHELL).catch(() => null);
        const hit = cache ? await cache.match(req).catch(() => undefined) : undefined;
        const netPromise = fetch(req)
          .then(async (res) => {
            if (res.ok) await putCache(CACHE_SHELL, req, res);
            return res;
          })
          .catch(() => null);
        if (hit) {
          netPromise.catch(() => {});
          return hit;
        }
        const net = await netPromise;
        return net || new Response('', { status: 504 });
      })()
    );
    return;
  }

  if (req.mode === 'navigate') {
    event.respondWith(
      (async () => {
        try {
          const res = await fetch(req, { cache: 'no-store' });
          if (res.ok) {
            if (safeNavigationShell(res)) await putCache(CACHE_SHELL, '/', res);
            return res;
          }
          return (await readCachedShell()) || res;
        } catch {
          return (await readCachedShell()) || new Response('Offline', { status: 503 });
        }
      })()
    );
  }
});

async function notifyClientsFlush() {
  const clients = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
  for (const client of clients) {
    try {
      client.postMessage({ type: 'FLUSH_OUTBOX' });
    } catch {
      /* */
    }
  }
}

self.addEventListener('sync', (event) => {
  if (event.tag === OUTBOX_TAG || event.tag === 'atlas-offline-inv-ops') {
    event.waitUntil(notifyClientsFlush());
  }
});

self.addEventListener('message', (event) => {
  // Only a same-origin window client may control this worker. Do not trust
  // the message body, a MessagePort, a worker, or a stale client identifier.
  if (event.origin !== self.location.origin || !event.source || typeof event.source.id !== 'string') return;
  if (event.data?.type !== 'REQUEST_SYNC' && event.data?.type !== 'SKIP_WAITING') return;
  event.waitUntil((async () => {
    const client = await self.clients.get(event.source.id);
    if (!client || client.type !== 'window') return;
    try {
      if (new URL(client.url).origin !== self.location.origin) return;
    } catch {
      return;
    }
    if (event.data.type === 'REQUEST_SYNC') await notifyClientsFlush();
    if (event.data.type === 'SKIP_WAITING') await self.skipWaiting();
  })());
});
