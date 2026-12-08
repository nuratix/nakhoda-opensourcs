// Nakhoda Global Edge Router — runs on Cloudflare's global anycast network.
// - No public ops dashboard or control-plane proxy routes.
// - Caches short-lived health snapshots from nakhoda-control (authenticated via WORKER_ROUTE_SECRET)
//   and ranks healthy PoPs locally using the two-tier load-band + Haversine algorithm.
// - Fails closed (503) when zero healthy nodes exist.
// - Retries only safe reads (GET/HEAD/OPTIONS) and never retries a request carrying a body.

let snapshotCache = {
  fetchedAt: 0,
  healthy: false,
  loadTieBand: 0.015,
  nodes: [],
  explicitlyEmpty: false,
};
let inflightRefresh = null;

const FRESH_MS = 5000;
const STALE_MAX_MS = 30000;

function haversineKm(lat1, lon1, lat2, lon2) {
  const rad = Math.PI / 180;
  const dLat = (lat2 - lat1) * rad;
  const dLon = (lon2 - lon1) * rad;
  const a =
    Math.sin(dLat / 2) ** 2 +
    Math.cos(lat1 * rad) * Math.cos(lat2 * rad) * Math.sin(dLon / 2) ** 2;
  return 6371 * 2 * Math.atan2(Math.sqrt(a), Math.sqrt(1 - a));
}

function edgeL7Block(url) {
  const pq = (url.pathname + url.search).toLowerCase();
  const bad = ['../', '..%2f', '%2e%2e', '/.env', '/.git', '/wp-login.php', '/etc/passwd', '<script', 'union%20select'];
  for (const pat of bad) {
    if (pq.includes(pat)) {
      return `Blocked by Nakhoda Edge Shield (${pat})`;
    }
  }
  if (pq.length > 8192) {
    return 'URI exceeds Nakhoda safety limit';
  }
  return null;
}

const MAX_SNAPSHOT_BYTES = 64 * 1024;
const MAX_SNAPSHOT_NODES = 100;

async function readSnapshotJSON(response, controller) {
  if (!response.body || Number(response.headers.get('content-length')) > MAX_SNAPSHOT_BYTES) {
    controller.abort();
    throw new Error('Missing or oversized control snapshot');
  }
  const reader = response.body.getReader();
  const text = new TextDecoder('utf-8', { fatal: true });
  let size = 0;
  let json = '';
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      size += value.byteLength;
      if (size > MAX_SNAPSHOT_BYTES) throw new Error('Oversized control snapshot');
      json += text.decode(value, { stream: true });
    }
    const snapshot = JSON.parse(json + text.decode());
    if (!Array.isArray(snapshot?.nodes) || snapshot.nodes.length > MAX_SNAPSHOT_NODES ||
        snapshot.nodes.some((n) => !n || typeof n.id !== 'string' ||
          typeof n.tunnel_host !== 'string' || !Number.isFinite(n.load_score))) {
      throw new Error('Invalid control snapshot');
    }
    return snapshot;
  } catch (err) {
    controller.abort();
    throw err;
  } finally {
    reader.releaseLock();
  }
}

async function fetchSnapshotFromControl(env) {
  const control = new URL(env.CONTROL_ORIGIN);
  if (control.protocol !== 'https:' || control.username || control.password ||
      control.pathname !== '/' || control.search || control.hash) {
    throw new Error('CONTROL_ORIGIN must be a bare HTTPS origin');
  }
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 1800);
  try {
    const resp = await fetch(new URL('/v1/snapshots', control).href, {
      signal: ctrl.signal,
      redirect: 'error',
      headers: { 'x-nakhoda-worker-secret': env.WORKER_ROUTE_SECRET || '' },
    });
    if (resp.status === 503) {
      snapshotCache = {
        fetchedAt: Date.now(),
        healthy: false,
        loadTieBand: 0.015,
        nodes: [],
        explicitlyEmpty: true,
      };
      return snapshotCache;
    }
    if (!resp.ok) {
      throw new Error(`control returned ${resp.status}`);
    }
    const data = await readSnapshotJSON(resp, ctrl);
    const nodes = data.nodes;
    snapshotCache = {
      fetchedAt: Date.now(),
      healthy: nodes.length > 0,
      loadTieBand: Number.isFinite(data.load_tie_band) ? data.load_tie_band : 0.015,
      nodes,
      explicitlyEmpty: nodes.length === 0,
    };
    return snapshotCache;
  } finally {
    clearTimeout(timer);
  }
}

async function getSnapshot(env, ctx) {
  const age = Date.now() - snapshotCache.fetchedAt;
  if (snapshotCache.fetchedAt > 0 && age < FRESH_MS) {
    return { snap: snapshotCache, source: 'nakhoda-snapshot-fresh' };
  }
  if (snapshotCache.fetchedAt > 0 && age < STALE_MAX_MS && snapshotCache.nodes.length > 0) {
    if (!inflightRefresh && ctx && typeof ctx.waitUntil === 'function') {
      inflightRefresh = fetchSnapshotFromControl(env)
        .catch(() => {})
        .finally(() => {
          inflightRefresh = null;
        });
      ctx.waitUntil(inflightRefresh);
    }
    return { snap: snapshotCache, source: 'nakhoda-snapshot-swr' };
  }
  try {
    const snap = await fetchSnapshotFromControl(env);
    return { snap, source: 'nakhoda-snapshot-live' };
  } catch (_) {
    if (snapshotCache.fetchedAt > 0 && age < STALE_MAX_MS && !snapshotCache.explicitlyEmpty) {
      return { snap: snapshotCache, source: 'nakhoda-snapshot-stale' };
    }
    return { snap: { healthy: false, loadTieBand: 0.015, nodes: [], explicitlyEmpty: true }, source: 'nakhoda-control-unreachable' };
  }
}

function rankTwoTier(nodes, lat, lon, hasGeo, loadTieBand) {
  if (!nodes || nodes.length === 0) return [];
  let minLoad = Infinity;
  const enriched = nodes.map((n) => {
    const load = Number(n.load_score ?? 0);
    if (load < minLoad) minLoad = load;
    const dist = hasGeo && Number.isFinite(n.lat) && Number.isFinite(n.lon)
      ? Math.round(haversineKm(lat, lon, n.lat, n.lon) * 10) / 10
      : 0;
    return { ...n, load_score: load, distance_km: dist };
  });

  const threshold = minLoad + loadTieBand;
  const tier1 = [];
  const tier2 = [];
  for (const c of enriched) {
    if (c.load_score <= threshold + 1e-9) tier1.push(c);
    else tier2.push(c);
  }

  tier1.sort((a, b) => {
    if (hasGeo && Math.abs(a.distance_km - b.distance_km) > 1.0) return a.distance_km - b.distance_km;
    if (Math.abs(a.load_score - b.load_score) > 1e-6) return a.load_score - b.load_score;
    return String(a.id).localeCompare(String(b.id));
  });

  tier2.sort((a, b) => {
    if (Math.abs(a.load_score - b.load_score) > 1e-6) return a.load_score - b.load_score;
    if (hasGeo && Math.abs(a.distance_km - b.distance_km) > 1.0) return a.distance_km - b.distance_km;
    return String(a.id).localeCompare(String(b.id));
  });

  return [...tier1, ...tier2];
}

function buildForwardRequest(request, targetUrl, env, extraHeaders = {}) {
  const headers = new Headers(request.headers);
  headers.delete('host');
  for (const name of [...headers.keys()]) {
    if (name.startsWith('x-nakhoda-')) headers.delete(name);
  }
  const clientIp = request.headers.get('cf-connecting-ip');
  if (clientIp) headers.set('x-nakhoda-client-ip', clientIp);
  if (env.CF_EDGE_SECRET) {
    headers.set('x-nakhoda-cf-secret', env.CF_EDGE_SECRET);
  }
  for (const [k, v] of Object.entries(extraHeaders)) {
    if (v !== undefined && v !== null) {
      headers.set(k, String(v));
    }
  }
  return new Request(targetUrl, {
    method: request.method,
    headers,
    body: request.method === 'GET' || request.method === 'HEAD' ? undefined : request.body,
    redirect: 'manual',
  });
}

export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);

    // Administrative routes are intentionally not served by the public Worker.
    if (url.pathname === '/nakhoda' || url.pathname.startsWith('/nakhoda/')) {
      return new Response(JSON.stringify({ error: 'not found' }), {
        status: 404,
        headers: { 'content-type': 'application/json', 'x-robots-tag': 'noindex, nofollow' },
      });
    }

    const blockReason = edgeL7Block(url);
    if (blockReason) {
      return new Response(
        JSON.stringify({
          network: 'Nakhoda',
          layer: 'cloudflare-worker-shield',
          blocked: true,
          error: blockReason,
        }),
        {
          status: 403,
          headers: {
            'content-type': 'application/json',
            'x-nakhoda-network': 'Nakhoda',
            'x-nakhoda-shield': 'blocked',
          },
        }
      );
    }

    const allowedHosts = new Set(String(env.POP_HOST_ALLOWLIST || '').split(',')
      .map((host) => host.trim().toLowerCase()).filter((host) => /^[a-z0-9-]+(?:\.[a-z0-9-]+)+$/.test(host)));
    if (!allowedHosts.size || !env.CF_EDGE_SECRET || !env.WORKER_ROUTE_SECRET || !env.CONTROL_ORIGIN) {
      return new Response('Routing not configured', { status: 503 });
    }
    const { snap, source } = await getSnapshot(env, ctx);
    if (!snap.healthy || snap.nodes.length === 0) {
      return new Response(
        JSON.stringify({
          network: 'Nakhoda',
          error: 'No healthy regional PoPs available',
          source,
        }),
        {
          status: 503,
          headers: {
            'content-type': 'application/json',
            'cache-control': 'no-store',
            'x-nakhoda-network': 'Nakhoda',
            'x-nakhoda-route-source': source,
          },
        }
      );
    }

    const cf = request.cf || {};
    const lat = Number.parseFloat(cf.latitude);
    const lon = Number.parseFloat(cf.longitude);
    const hasGeo = Number.isFinite(lat) && Number.isFinite(lon);

    const ordered = rankTwoTier(
      snap.nodes.filter((n) => typeof n.tunnel_host === 'string' && allowedHosts.has(n.tunnel_host)),
      lat, lon, hasGeo, snap.loadTieBand,
    );
    if (!ordered.length) return new Response('No configured regional PoPs available', { status: 503 });

    const isUpgrade = (request.headers.get('upgrade') || '').toLowerCase() === 'websocket';
    if (isUpgrade) {
      const candidate = ordered[0];
      const host = candidate.tunnel_host;
      const target = `https://${host}${url.pathname}${url.search}`;
      return fetch(
        buildForwardRequest(request, target, env, {
          'x-nakhoda-routed-pop': candidate.id,
          'x-nakhoda-route-source': source,
        })
      );
    }

    const colo = cf.colo || 'EDGE';
    const isSafeRead = request.method === 'GET' || request.method === 'HEAD' || request.method === 'OPTIONS';
    const canRetry = isSafeRead && request.body === null;

    const maxAttempts = canRetry ? ordered.length : 1;
    for (let i = 0; i < maxAttempts; i++) {
      const candidate = ordered[i];
      const host = candidate.tunnel_host;
      const target = `https://${host}${url.pathname}${url.search}`;
      try {
        const resp = await fetch(
          buildForwardRequest(request, target, env, {
            'x-nakhoda-routed-pop': candidate.id,
            'x-nakhoda-route-source': source,
          })
        );
        if (resp.status >= 502 && resp.status <= 504 && canRetry && i + 1 < maxAttempts) {
          continue;
        }
        const outHeaders = new Headers(resp.headers);
        outHeaders.set('x-nakhoda-network', 'Nakhoda');
        outHeaders.set('x-nakhoda-edge-colo', colo);
        outHeaders.set('x-nakhoda-target-pop', candidate.id);
        outHeaders.set('x-nakhoda-target-region', candidate.region);
        outHeaders.set('x-nakhoda-route-source', source);
        outHeaders.set('x-nakhoda-load-score', String(candidate.load_score ?? 0));
        outHeaders.set('x-nakhoda-distance-km', String(candidate.distance_km ?? 0));
        return new Response(resp.body, { status: resp.status, headers: outHeaders });
      } catch (_) {
        if (!canRetry || i + 1 >= maxAttempts) {
          break;
        }
      }
    }

    return new Response(
      JSON.stringify({
        network: 'Nakhoda',
        error: 'Regional PoP request failed',
      }),
      {
        status: 503,
        headers: { 'content-type': 'application/json', 'x-nakhoda-network': 'Nakhoda' },
      }
    );
  },
};
