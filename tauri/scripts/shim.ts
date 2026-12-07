/**
 * shim.ts — the `browser` global and the network override for the Tauri build.
 *
 * This is the Tauri port of web/desktop/src/browserShim.ts + web/desktop/src/dnr.ts.
 * The extension lib (web/extension/lib) is written against the WebExtension
 * `browser` global; here it is backed by Tauri commands instead of Electron.
 *
 * Two differences from Electron, both deliberate and documented:
 *  - There is no separate main process: the bridge engine runs in the main
 *    window's own world (this init script), so the lib's `fetch` IS the
 *    page's fetch, and the DNR rules are applied in this override instead
 *    of in Chromium's network stack. The rule tables are a verbatim port
 *    of web/extension/lib/rules.ts (page rules 1–7), lyricsFetch.ts
 *    (rule 200), spotify.ts (rules 300–303) and discord.ts (rule 400).
 *    Session rules are installed lazily by the lib itself, exactly as in
 *    the browser/Electron builds, through updateSessionRules below.
 *  - `tabIds: [-1]` and `initiatorDomains` have no meaning here (every
 *    request through this override is the app's own), so the matcher
 *    ignores them, as the coordinator's verified spec decided.
 */

export type InvokeFn = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;

export interface ShimLog {
  (message: string): void;
}

/* ------------------------------------------------------------------ */
/* declarativeNetRequest, ported from web/desktop/src/dnr.ts           */
/* ------------------------------------------------------------------ */

export interface HeaderInfo {
  header: string;
  operation: 'set' | 'remove' | 'append';
  value?: string;
}

export interface DnrRule {
  id: number;
  priority: number;
  urlFilter?: string;
  resourceTypes?: string[];
  requestHeaders?: HeaderInfo[];
}

/**
 * `||host/path*part` → a regex over the whole URL (DNR's urlFilter syntax:
 * `||` anchors a domain, `|` the start or end, `*` is anything, `^` a separator).
 * Verbatim from web/desktop/src/dnr.ts.
 */
export function compileUrlFilter(filter: string): RegExp {
  let source = '';
  let rest = filter;
  if (rest.startsWith('||')) {
    source = '^[a-z][a-z0-9+.-]*://(?:[^/?#]*\\.)?';
    rest = rest.slice(2);
  } else if (rest.startsWith('|')) {
    source = '^';
    rest = rest.slice(1);
  }
  const anchoredEnd = rest.endsWith('|');
  if (anchoredEnd) rest = rest.slice(0, -1);
  for (const char of rest) {
    if (char === '*') source += '.*';
    else if (char === '^') source += '(?:[^a-zA-Z0-9_.%-]|$)';
    else source += char.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&');
  }
  if (anchoredEnd) source += '$';
  return new RegExp(source, 'i');
}

interface CompiledRule {
  rule: DnrRule;
  url: RegExp | null;
}

/**
 * The page rules (dynamic, ids 1–7) from web/extension/lib/rules.ts.
 * In Electron main.ts installs them natively; here they are the initial
 * dynamic-rule state, because the page's requests go through this override.
 * Rules 3–5 carry no request headers (they only added CORS response
 * headers in the browser); they are listed for completeness and change
 * nothing here — the response comes through `invoke`, so there is no CORS.
 */
const PAGE_RULES: DnrRule[] = [
  {
    id: 1,
    priority: 1,
    urlFilter: '||music.youtube.com/youtubei/',
    resourceTypes: ['xmlhttprequest'],
    requestHeaders: [
      { header: 'Origin', operation: 'set', value: 'https://music.youtube.com' },
      { header: 'Referer', operation: 'set', value: 'https://music.youtube.com/' },
      { header: 'X-Origin', operation: 'set', value: 'https://music.youtube.com' },
    ],
  },
  {
    id: 2,
    priority: 1,
    urlFilter: '||www.youtube.com/youtubei/',
    resourceTypes: ['xmlhttprequest'],
    requestHeaders: [
      { header: 'Origin', operation: 'set', value: 'https://www.youtube.com' },
      { header: 'Referer', operation: 'set', value: 'https://www.youtube.com/' },
      { header: 'X-Origin', operation: 'set', value: 'https://www.youtube.com' },
    ],
  },
  { id: 3, priority: 1, urlFilter: '||www.youtube.com/sw.js_data', resourceTypes: ['xmlhttprequest'] },
  { id: 4, priority: 1, urlFilter: '||www.youtube.com/iframe_api', resourceTypes: ['xmlhttprequest'] },
  { id: 5, priority: 1, urlFilter: '||www.youtube.com/s/player/', resourceTypes: ['xmlhttprequest'] },
  {
    id: 6,
    priority: 1,
    urlFilter: '||googlevideo.com/',
    resourceTypes: ['xmlhttprequest', 'media'],
    requestHeaders: [
      { header: 'Origin', operation: 'set', value: 'https://www.youtube.com' },
      { header: 'Referer', operation: 'set', value: 'https://www.youtube.com/' },
    ],
  },
  {
    id: 7,
    priority: 2,
    urlFilter: '||googlevideo.com/*c=VISIONOS',
    resourceTypes: ['xmlhttprequest', 'media'],
    requestHeaders: [
      { header: 'Origin', operation: 'remove' },
      { header: 'Referer', operation: 'remove' },
    ],
  },
];

const dynamicRules = new Map<number, CompiledRule>();
const sessionRules = new Map<number, CompiledRule>();

function compile(rule: DnrRule): CompiledRule {
  return { rule, url: rule.urlFilter ? compileUrlFilter(rule.urlFilter) : null };
}

for (const rule of PAGE_RULES) dynamicRules.set(rule.id, compile(rule));

export function updateRules(
  scope: 'dynamic' | 'session',
  options: { removeRuleIds?: number[]; addRules?: DnrRule[] },
): void {
  const rules = scope === 'dynamic' ? dynamicRules : sessionRules;
  for (const id of options.removeRuleIds ?? []) rules.delete(id);
  for (const rule of options.addRules ?? []) rules.set(rule.id, compile(rule));
}

function matching(url: string, resourceType: string): DnrRule[] {
  const found: DnrRule[] = [];
  // Session rules first, then dynamic — DNR checks them in that order and
  // the sort is stable, so equal priorities keep session before dynamic.
  for (const rules of [sessionRules, dynamicRules]) {
    for (const { rule, url: re } of rules.values()) {
      if (re && !re.test(url)) continue;
      if (rule.resourceTypes && !rule.resourceTypes.includes(resourceType)) continue;
      found.push(rule);
    }
  }
  return found.sort((a, b) => (b.priority ?? 1) - (a.priority ?? 1));
}

/**
 * Applies `infos` to `headers` (case-insensitively), skipping headers a
 * higher-priority rule already changed: DNR lets the first one win.
 * Verbatim from web/desktop/src/dnr.ts.
 */
function applyRuleHeaders(
  headers: Record<string, string>,
  infos: HeaderInfo[] | undefined,
  touched: Set<string>,
): void {
  for (const info of infos ?? []) {
    const name = info.header.toLowerCase();
    if (touched.has(name)) continue;
    touched.add(name);
    for (const key of Object.keys(headers)) if (key.toLowerCase() === name) delete headers[key];
    if (info.operation === 'set' && info.value !== undefined) headers[info.header] = info.value;
    if (info.operation === 'append' && info.value !== undefined) headers[info.header] = info.value;
  }
}

/** The headers the override sends for a request, after the DNR rules. */
export function headersFor(url: string, resourceType: string, given: Record<string, string>): Record<string, string> {
  const headers: Record<string, string> = { ...given };
  const touched = new Set<string>();
  for (const rule of matching(url, resourceType)) applyRuleHeaders(headers, rule.requestHeaders, touched);
  return headers;
}

/* ------------------------------------------------------------------ */
/* Body encoding for rust_fetch                                        */
/* ------------------------------------------------------------------ */

export interface EncodedBody {
  encoding: 'text' | 'base64';
  body: string;
}

export async function encodeBody(body: unknown): Promise<EncodedBody | null> {
  if (body === undefined || body === null) return null;
  if (typeof body === 'string') return { encoding: 'text', body };
  if (body instanceof URLSearchParams) return { encoding: 'text', body: body.toString() };
  if (body instanceof FormData) return { encoding: 'text', body: new URLSearchParams(body as never).toString() };
  if (body instanceof Blob) {
    const buf = new Uint8Array(await body.arrayBuffer());
    return { encoding: 'base64', body: toBase64(buf) };
  }
  if (body instanceof ArrayBuffer) return { encoding: 'base64', body: toBase64(new Uint8Array(body)) };
  if (ArrayBuffer.isView(body as ArrayBufferView)) {
    const view = body as ArrayBufferView;
    return {
      encoding: 'base64',
      body: toBase64(new Uint8Array(view.buffer, view.byteOffset, view.byteLength)),
    };
  }
  if (typeof ReadableStream !== 'undefined' && body instanceof ReadableStream) {
    const reader = (body as ReadableStream<Uint8Array>).getReader();
    const chunks: Uint8Array[] = [];
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value) chunks.push(value);
    }
    const total = chunks.reduce((n, c) => n + c.length, 0);
    const buf = new Uint8Array(total);
    let offset = 0;
    for (const chunk of chunks) {
      buf.set(chunk, offset);
      offset += chunk.length;
    }
    return { encoding: 'base64', body: toBase64(buf) };
  }
  return { encoding: 'text', body: String(body) };
}

export function toBase64(bytes: Uint8Array): string {
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

export function fromBase64(text: string): Uint8Array {
  const binary = atob(text);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

/* ------------------------------------------------------------------ */
/* The unified fetch override                                          */
/* ------------------------------------------------------------------ */

export interface RustFetchResult {
  status: number;
  status_text: string;
  headers: [string, string][];
  url: string;
  body_encoding: 'text' | 'base64';
  body: string;
}

async function rustFetchViaInvoke(
  invoke: InvokeFn,
  url: string,
  method: string,
  headers: Record<string, string>,
  body: EncodedBody | null,
): Promise<Response> {
  const result = (await invoke('rust_fetch', {
    url,
    method,
    headers: Object.entries(headers),
    body: body?.body ?? null,
    bodyEncoding: body?.encoding ?? null,
  })) as RustFetchResult;
  const contentType = result.headers.find(([k]) => k.toLowerCase() === 'content-type')?.[1] ?? '';
  void contentType;
  const payload: BodyInit = result.body_encoding === 'base64' ? fromBase64(result.body) : result.body;
  const response = new Response(payload, {
    status: result.status,
    statusText: result.status_text,
    headers: result.headers,
  });
  // Response.url is read-only; the lib reports it back (ytFetch). Same
  // trick as Electron's browserShim (sessionFetch).
  Object.defineProperty(response, 'url', { value: result.url });
  return response;
}

function isAppOriginUrl(url: string): boolean {
  try {
    const parsed = new URL(url);
    return parsed.protocol === 'tauri:' || parsed.protocol === 'bitchord-media:';
  } catch {
    return false;
  }
}

/**
 * Replaces the page's fetch with one that routes through Rust (no CORS,
 * cookies attached by the caller, DNR rules applied here). Requests the
 * app itself serves (tauri://, bitchord-media://, blob:, data:) go to the
 * original fetch untouched.
 */
export function installFetchOverride(invoke: InvokeFn, log: ShimLog): void {
  const originalFetch = window.fetch.bind(window);
  const appOrigin = window.location.origin;

  async function overriddenFetch(input: string | URL | Request, init?: RequestInit): Promise<Response> {
    const url = input instanceof Request ? input.url : String(input);
    let absolute: string;
    try {
      absolute = new URL(url, window.location.href).href;
    } catch {
      return originalFetch(input, init);
    }
    const protocol = new URL(absolute).protocol;
    if (protocol === 'blob:' || protocol === 'data:' || isAppOriginUrl(absolute)) {
      return originalFetch(input, init);
    }
    if (absolute.startsWith(appOrigin) && !absolute.startsWith('http')) {
      // Same-origin app asset (tauri://localhost/…): let the browser serve it.
      return originalFetch(input, init);
    }
    const headers = new Headers(init?.headers ?? (input instanceof Request ? input.headers : undefined));
    const given: Record<string, string> = {};
    headers.forEach((value, key) => {
      given[key] = value;
    });
    const finalHeaders = headersFor(absolute, 'xmlhttprequest', given);
    const requestBody =
      init?.body ??
      (input instanceof Request && input.method !== 'GET' && input.method !== 'HEAD'
        ? await input.clone().arrayBuffer().catch(() => null)
        : null);
    const body = await encodeBody(requestBody);
    const method = (init?.method ?? (input instanceof Request ? input.method : 'GET')).toUpperCase();
    const signal = init?.signal ?? (input instanceof Request ? input.signal : null);
    if (signal?.aborted) throw new DOMException('The user aborted a request.', 'AbortError');
    const invokePromise = rustFetchViaInvoke(invoke, absolute, method, finalHeaders, body);
    if (!signal) return invokePromise;
    // Tauri invoke cannot be cancelled; on abort, reject here and let the
    // Rust request finish unseen. The 120 s Rust timeout bounds it.
    return await Promise.race([
      invokePromise,
      new Promise<never>((_resolve, reject) => {
        signal.addEventListener(
          'abort',
          () => reject(new DOMException('The user aborted a request.', 'AbortError')),
          { once: true },
        );
      }),
    ]).catch((error: unknown) => {
      if (error instanceof DOMException && error.name === 'AbortError') throw error;
      if (signal.aborted) throw new DOMException('The user aborted a request.', 'AbortError');
      throw error;
    });
  }

  window.fetch = overriddenFetch as typeof window.fetch;
  log('BitChord: fetch override installed (requests go through Rust, no CORS).');
}

/* ------------------------------------------------------------------ */
/* The XMLHttpRequest override (Shaka's media requests use XHR)        */
/* ------------------------------------------------------------------ */

/**
 * A minimal but faithful XHR backed by the same Rust fetch. Shaka's
 * networking engine drives it with onreadystatechange/onload/onerror/
 * ontimeout and responseType 'arraybuffer' | 'text' | 'json'.
 * Only asynchronous requests are supported (Shaka never uses sync XHR);
 * a sync open() throws, as the spec allows the browser to refuse it.
 */
export function installXhrOverride(invoke: InvokeFn, log: ShimLog): void {
  const NativeXHR = window.XMLHttpRequest;

  class TauriXHR extends NativeXHR {
    #method = 'GET';
    #url = '';
    #async = true;
    #requestHeaders: Record<string, string> = {};
    #responseHeaders: [string, string][] = [];
    #status = 0;
    #statusText = '';
    #response: unknown = null;
    #responseText = '';
    #responseURL = '';
    #readyState = 0;
    #aborted = false;
    #timeoutMs = 0;

    open(method: string, url: string | URL, async = true): void {
      if (!async) throw new DOMException('Synchronous XHR is not supported in BitChord.', 'InvalidAccessError');
      this.#method = method.toUpperCase();
      this.#url = String(url);
      this.#async = async;
      this.#setReadyState(1);
    }

    override setRequestHeader(name: string, value: string): void {
      this.#requestHeaders[name] = value;
    }

    override get timeout(): number {
      return this.#timeoutMs;
    }

    override set timeout(ms: number) {
      this.#timeoutMs = ms;
    }

    override get readyState(): number {
      return this.#readyState;
    }

    override get status(): number {
      return this.#status;
    }

    override get statusText(): string {
      return this.#statusText;
    }

    override get response(): unknown {
      return this.#response;
    }

    override get responseText(): string {
      return this.#responseText;
    }

    override get responseURL(): string {
      return this.#responseURL;
    }

    override getResponseHeader(name: string): string | null {
      const lower = name.toLowerCase();
      const found = this.#responseHeaders.find(([k]) => k.toLowerCase() === lower);
      return found ? found[1] : null;
    }

    override getAllResponseHeaders(): string {
      return this.#responseHeaders.map(([k, v]) => `${k}: ${v}`).join('\r\n');
    }

    override abort(): void {
      this.#aborted = true;
      this.#setReadyState(0);
      this.dispatchEvent(new Event('abort'));
      if (typeof this.onabort === 'function') this.onabort(new ProgressEvent('abort', { target: this }));
    }

    override send(body?: Document | XMLHttpRequestBodyInit | null): void {
      void (async () => {
        try {
          let absolute: string;
          try {
            absolute = new URL(this.#url, window.location.href).href;
          } catch {
            throw new TypeError(`Invalid URL: ${this.#url}`);
          }
          const protocol = new URL(absolute).protocol;
          if (protocol === 'blob:' || protocol === 'data:' || isAppOriginUrl(absolute)) {
            // Not a network request: hand it to a native XHR.
            const native = new NativeXHR();
            native.open(this.#method, absolute, true);
            for (const [k, v] of Object.entries(this.#requestHeaders)) native.setRequestHeader(k, v);
            native.responseType = this.responseType;
            native.timeout = this.#timeoutMs;
            native.onreadystatechange = () => {
              this.#status = native.status;
              this.#statusText = native.statusText;
              this.#response = native.response;
              this.#responseText = native.responseText;
              this.#responseURL = native.responseURL;
              this.#setReadyState(native.readyState);
              if (native.readyState === 4) this.#finish(native.status >= 200 && native.status < 300);
            };
            native.onerror = () => this.#finish(false);
            native.ontimeout = () => this.#finish(false, true);
            native.send(body as XMLHttpRequestBodyInit | null);
            return;
          }
          const encoded = await encodeBody(body ?? null);
          const finalHeaders = headersFor(absolute, 'xmlhttprequest', { ...this.#requestHeaders });
          const result = (await invoke('rust_fetch', {
            url: absolute,
            method: this.#method,
            headers: Object.entries(finalHeaders),
            body: encoded?.body ?? null,
            bodyEncoding: encoded?.encoding ?? null,
          })) as RustFetchResult;
          if (this.#aborted) return;
          this.#status = result.status;
          this.#statusText = result.status_text;
          this.#responseHeaders = result.headers;
          this.#responseURL = result.url;
          const bytes = result.body_encoding === 'base64' ? fromBase64(result.body) : new TextEncoder().encode(result.body);
          const type = this.responseType;
          if (type === 'arraybuffer') {
            this.#response = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
            this.#responseText = '';
          } else if (type === 'json') {
            const text = new TextDecoder().decode(bytes);
            this.#responseText = text;
            try {
              this.#response = JSON.parse(text);
            } catch {
              this.#response = null;
            }
          } else {
            this.#responseText = new TextDecoder().decode(bytes);
            this.#response = this.#responseText;
          }
          this.#setReadyState(2);
          this.#setReadyState(3);
          this.#setReadyState(4);
          this.#finish(result.status >= 200 && result.status < 300);
        } catch (error) {
          if (this.#aborted) return;
          log(`BitChord: XHR to ${this.#url} failed: ${error instanceof Error ? error.message : String(error)}`);
          this.#setReadyState(4);
          this.#finish(false);
        }
      })();
    }

    #setReadyState(state: number): void {
      this.#readyState = state;
      this.dispatchEvent(new Event('readystatechange'));
      if (typeof this.onreadystatechange === 'function') this.onreadystatechange(new Event('readystatechange'));
    }

    #finish(ok: boolean, timedOut = false): void {
      if (timedOut) {
        this.dispatchEvent(new ProgressEvent('timeout', { target: this }));
        if (typeof this.ontimeout === 'function') this.ontimeout(new ProgressEvent('timeout', { target: this }));
        return;
      }
      this.dispatchEvent(new ProgressEvent('load', { target: this }));
      if (ok) {
        if (typeof this.onload === 'function') this.onload(new ProgressEvent('load', { target: this }));
      } else {
        this.dispatchEvent(new ProgressEvent('error', { target: this }));
        if (typeof this.onerror === 'function') this.onerror(new ProgressEvent('error', { target: this }));
      }
      this.dispatchEvent(new ProgressEvent('loadend', { target: this }));
      if (typeof this.onloadend === 'function') this.onloadend(new ProgressEvent('loadend', { target: this }));
    }
  }

  window.XMLHttpRequest = TauriXHR as unknown as typeof XMLHttpRequest;
  log('BitChord: XMLHttpRequest override installed (Shaka media requests go through Rust).');
}

/* ------------------------------------------------------------------ */
/* The `browser` global, ported from web/desktop/src/browserShim.ts    */
/* ------------------------------------------------------------------ */

export const EXTENSION_ORIGIN = 'bitchord-extension://app';

export interface TabsHostLike {
  open(url: string, provider: string): Promise<number>;
  list(): Promise<{ id: number; url: string }[]>;
  close(id: number): void;
}

export interface BrowserShimOptions {
  invoke: InvokeFn;
  log: ShimLog;
  bridgeVersion: string;
  /** The sign-in windows, provided by tauri-init.ts (Rust-backed). */
  tabsHost: TabsHostLike;
  /** Called when the lib opens an extension page (e.g. /discord.html). */
  onExtensionPage?: (path: string) => void | Promise<void>;
}

type CookieListener = (info: { cookie: Record<string, unknown>; removed: boolean; cause: string }) => void;

function providerForUrl(url: string): string {
  const host = new URL(url).hostname;
  if (host.endsWith('google.com') || host.endsWith('youtube.com') || host.endsWith('gstatic.com')) return 'google';
  if (host.endsWith('spotify.com')) return 'spotify';
  if (host.endsWith('discord.com')) return 'discord';
  return 'other';
}

function patternMatches(pattern: string, url: string): boolean {
  const regex = new RegExp(`^${pattern.replace(/[.+?^${}()|[\]\\/]/g, '\\$&').replace(/\*/g, '.*')}$`);
  return regex.test(url);
}

export function installBrowserShim(options: BrowserShimOptions): Record<string, unknown> {
  const { invoke, log, bridgeVersion, tabsHost } = options;
  const cookieListeners = new Set<CookieListener>();
  const storageListeners = new Set<(changes: Record<string, unknown>, area: string) => void>();
  let cookieWatching = false;

  function watchCookies(): void {
    if (cookieWatching) return;
    cookieWatching = true;
    // The Rust cookie poller emits `bitchord-cookie-changed`; the event
    // bridge is wired by tauri-init.ts via __setCookieEventBridge, which
    // re-reads the cookie and fans the event out to the listeners below.
  }

  // Cookie change events arrive through the Tauri event bridge, wired by
  // tauri-init.ts (it calls `installCookieEventBridge` below with the
  // listen function once __TAURI__ is ready).
  let cookieEventBridge: ((handler: (name: string, domain: string) => void) => void) | null = null;
  async function fireCookieChanged(name: string, domain: string): Promise<void> {
    let cookie: Record<string, unknown> | null = null;
    let removed = false;
    try {
      const found = (await invoke('get_cookie', { url: `https://${domain}/`, name })) as Record<string, unknown> | null;
      cookie = found;
      removed = found === null;
    } catch {
      removed = true;
    }
    const info = {
      cookie: cookie ?? { name, domain, value: '', path: '/', secure: false, httpOnly: false, session: true },
      removed,
      cause: 'explicit',
    };
    for (const listener of cookieListeners) {
      try {
        listener(info);
      } catch (error) {
        log(`BitChord: cookie listener failed: ${error instanceof Error ? error.message : String(error)}`);
      }
    }
  }

  const shim: Record<string, any> = {
    runtime: {
      id: 'bitchord-desktop',
      getURL: (path: string) => `${EXTENSION_ORIGIN}${path.startsWith('/') ? '' : '/'}${path}`,
      getManifest: () => ({ version: bridgeVersion, manifest_version: 3, name: 'BitChord' }),
      getPlatformInfo: async () => ({ os: 'win', arch: 'x86-64' }),
    },
    cookies: {
      async get({ url, name }: { url: string; name: string }) {
        const cookie = (await invoke('get_cookie', { url, name })) as Record<string, unknown> | null;
        return cookie;
      },
      async getAll(filter: { url?: string; name?: string; domain?: string }) {
        const cookies = (await invoke('get_cookies_for_url', {
          url: filter.url ?? `https://${filter.domain ?? 'music.youtube.com'}/`,
        })) as Record<string, unknown>[];
        return cookies.filter((c) => (filter.name === undefined || c.name === filter.name) && (filter.domain === undefined || String(c.domain).endsWith(filter.domain)));
      },
      onChanged: {
        addListener(listener: CookieListener) {
          watchCookies();
          cookieListeners.add(listener);
          if (cookieEventBridge) cookieEventBridge((name, domain) => void fireCookieChanged(name, domain));
        },
        removeListener(listener: CookieListener) {
          cookieListeners.delete(listener);
        },
      },
    },
    declarativeNetRequest: {
      async updateDynamicRules(opts: { removeRuleIds?: number[]; addRules?: DnrRule[] }) {
        updateRules('dynamic', opts);
      },
      async updateSessionRules(opts: { removeRuleIds?: number[]; addRules?: DnrRule[] }) {
        updateRules('session', opts);
      },
    },
    storage: {
      local: {
        get: async (keys?: string | string[] | Record<string, unknown> | null) => {
          const all = (await invoke('storage_get', {})) as Record<string, unknown>;
          if (keys === undefined || keys === null) return all;
          if (typeof keys === 'string') return { [keys]: all[keys] };
          if (Array.isArray(keys)) {
            const out: Record<string, unknown> = {};
            for (const key of keys) out[key] = all[key];
            return out;
          }
          const out: Record<string, unknown> = {};
          for (const [key, fallback] of Object.entries(keys)) out[key] = key in all ? all[key] : fallback;
          return out;
        },
        set: async (items: Record<string, unknown>) => {
          await invoke('storage_set', { items });
          const changes: Record<string, unknown> = {};
          for (const [key, value] of Object.entries(items)) changes[key] = { newValue: value };
          for (const listener of storageListeners) listener(changes, 'local');
        },
        remove: async (keys: string | string[]) => {
          await invoke('storage_remove', { keys: Array.isArray(keys) ? keys : [keys] });
          const changes: Record<string, unknown> = {};
          for (const key of Array.isArray(keys) ? keys : [keys]) changes[key] = {};
          for (const listener of storageListeners) listener(changes, 'local');
        },
        clear: async () => {
          await invoke('storage_clear', {});
          for (const listener of storageListeners) listener({}, 'local');
        },
      },
      onChanged: {
        addListener(listener: (changes: Record<string, unknown>, area: string) => void) {
          storageListeners.add(listener);
        },
        removeListener(listener: (changes: Record<string, unknown>, area: string) => void) {
          storageListeners.delete(listener);
        },
      },
    },
    permissions: {
      contains: async () => true,
      request: async () => true,
    },
    tabs: {
      async create({ url }: { url: string; active?: boolean }) {
        if (url.startsWith(EXTENSION_ORIGIN)) {
          const path = url.slice(EXTENSION_ORIGIN.length);
          if (options.onExtensionPage) await options.onExtensionPage(path);
          return { id: undefined, url };
        }
        const id = await tabsHost.open(url, providerForUrl(url));
        return { id, url };
      },
      async query({ url }: { url?: string | string[] }) {
        const patterns = url === undefined ? null : Array.isArray(url) ? url : [url];
        const tabs = await tabsHost.list();
        return tabs.filter((tab) => !patterns || patterns.some((p) => patternMatches(p, tab.url)));
      },
      async remove(ids: number | number[]) {
        for (const id of Array.isArray(ids) ? ids : [ids]) tabsHost.close(id);
      },
    },
    scripting: {
      async executeScript({ target, func, args = [] }: { target: { tabId: number }; func: (...args: unknown[]) => unknown; args?: unknown[]; world?: string }) {
        const source = `(${func.toString()})(...${JSON.stringify(args)})`;
        const result = await invoke('eval_in_window', { label: `auth-${target.tabId}`, source });
        return [{ frameId: 0, result }];
      },
    },
    /** Wired by tauri-init.ts once __TAURI__.event is ready. */
    __setCookieEventBridge(bridge: (handler: (name: string, domain: string) => void) => void) {
      cookieEventBridge = bridge;
      if (cookieListeners.size > 0) bridge((name, domain) => void fireCookieChanged(name, domain));
    },
  };

  const globals = globalThis as Record<string, unknown>;
  globals.browser = shim;
  globals.chrome = shim;
  return shim;
}

/* ------------------------------------------------------------------ */
/* navigator.userAgent: Chrome-style, as Electron's chromeUserAgent()  */
/* ------------------------------------------------------------------ */

/**
 * The lib reads the user agent for Spotify's and Discord's client
 * descriptions. WebView2's own UA would say so; the page and the Rust
 * client use the same Chrome-style string Electron used.
 */
export function installUserAgentOverride(): string {
  const real = window.navigator.userAgent;
  const match = /Chrome\/(\d+)\./.exec(real);
  const major = match ? match[1] : '139';
  const ua = `Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/${major}.0.0.0 Safari/537.36`;
  try {
    Object.defineProperty(window.navigator, 'userAgent', { configurable: true, get: () => ua });
  } catch {
    // If WebView2 seals navigator, the real UA stays; the Rust client
    // still gets its own UA from set_user_agent with this same string.
  }
  return ua;
}

/* ------------------------------------------------------------------ */
/* Link interception: window.open + target=_blank anchors              */
/* ------------------------------------------------------------------ */

/**
 * The page opens Google sign-in with a plain `<a target="_blank">` and
 * `window.open(...)` (AccountButton.tsx). A Tauri webview has no new-window
 * handling, so both are routed here: in-app hosts open a sign-in window,
 * everything else opens in the system browser. `route` is provided by
 * tauri-init.ts (it calls the Rust commands). What this misses
 * (middle-clicks, links inside iframes) is caught by the Rust
 * `on_new_window` backstop on the main window (main.rs).
 */
export function installLinkInterceptor(route: (url: string) => Promise<void>, log: ShimLog): void {
  const originalOpen = window.open.bind(window);
  window.open = ((url?: string | URL, _target?: string, _features?: string) => {
    if (url === undefined) return null;
    void route(String(url)).catch((error: unknown) =>
      log(`BitChord: could not open ${url}: ${error instanceof Error ? error.message : String(error)}`),
    );
    return null;
  }) as typeof window.open;
  void originalOpen;

  document.addEventListener(
    'click',
    (event) => {
      const anchor = (event.target as HTMLElement | null)?.closest?.('a[target="_blank"], a[target="_new"]') as HTMLAnchorElement | null;
      if (!anchor || !anchor.href) return;
      let absolute: string;
      try {
        absolute = new URL(anchor.href, window.location.href).href;
      } catch {
        return;
      }
      if (!absolute.startsWith('http://') && !absolute.startsWith('https://')) return;
      if (absolute.startsWith(window.location.origin)) return; // Same-origin: leave it.
      event.preventDefault();
      event.stopPropagation();
      void route(absolute).catch((error: unknown) =>
        log(`BitChord: could not open ${absolute}: ${error instanceof Error ? error.message : String(error)}`),
      );
    },
    true,
  );
  log('BitChord: link interceptor installed (sign-in opens a window, other links open in the browser).');
}
