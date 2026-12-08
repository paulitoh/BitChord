/**
 * tauri-init.ts — the Tauri build's initialization script.
 *
 * Runs in the main window before the page loads (Tauri `initialization_script`,
 * the pattern proven by WhatsApp PC's wa-nav.js). It is the Tauri equivalent
 * of Electron's main.ts + preload.ts, running in the page's own world:
 *
 *  - installs the `browser` shim (./shim.ts) the extension lib is written
 *    against, backed by Tauri commands instead of Electron;
 *  - overrides fetch/XHR so the page's and the engine's requests go
 *    through Rust (no CORS, DNR rules applied in JS);
 *  - runs the bridge engine (web/extension/lib) in this world and serves
 *    it over the page's window messages, exactly as the Firefox relay and
 *    Electron's preload do (detectExtension / relayBridge are unchanged);
 *  - exposes window.bitchordDesktop (the preload.ts API, minus the
 *    taskbar thumbar, which the page treats as optional).
 *
 * The extension lib is imported dynamically, AFTER the `browser` global
 * exists — static imports would evaluate the lib before the shim is in
 * place. `__BRIDGE_VERSION__`, `__DISCORD_PRESENCE__` and
 * `__ADDON_AUTH_URL__` are esbuild defines (scripts/build-bridge.mjs).
 */

import {
  BRIDGE_CHANNEL,
  errorResponse,
  isBridgeRequest,
  okResponse,
  type BridgeEvent,
  type BridgeRequest,
  type BridgeResponse,
  type Capability,
} from '@bitchord/shared/bridge';
import {
  EXTENSION_ORIGIN,
  installBrowserShim,
  installFetchOverride,
  installLinkInterceptor,
  installUserAgentOverride,
  installXhrOverride,
  toBase64,
} from './shim';

declare const __BRIDGE_VERSION__: string;

const log = (message: string): void => console.log(`[BitChord] ${message}`);
const warn = (message: string, error?: unknown): void =>
  console.warn(`[BitChord] ${message}`, error ?? '');

type TauriGlobal = {
  core: { invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown> };
  event: {
    listen: <T>(event: string, handler: (event: { payload: T }) => void) => Promise<() => void>;
  };
};

async function waitForTauri(timeoutMs = 5000): Promise<TauriGlobal | null> {
  const started = Date.now();
  for (;;) {
    const candidate = (window as unknown as { __TAURI__?: TauriGlobal }).__TAURI__;
    if (candidate?.core?.invoke && candidate?.event?.listen) return candidate;
    if (Date.now() - started > timeoutMs) return null;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
}

/** Hosts whose links open a sign-in window instead of the system browser (windows.ts). */
const IN_APP_HOSTS = ['google.com', 'youtube.com', 'gstatic.com', 'spotify.com', 'discord.com'];

function providerForUrl(url: string): 'google' | 'spotify' | 'discord' | null {
  let host: string;
  try {
    host = new URL(url).hostname;
  } catch {
    return null;
  }
  if (host.endsWith('google.com') || host.endsWith('youtube.com') || host.endsWith('gstatic.com')) return 'google';
  if (host.endsWith('spotify.com')) return 'spotify';
  if (host.endsWith('discord.com')) return 'discord';
  return null;
}

async function init(): Promise<void> {
  const tauri = await waitForTauri();
  if (!tauri) {
    console.error('[BitChord] window.__TAURI__ never appeared; the bridge cannot start. The page will report the extension as missing.');
    return;
  }
  const invoke = tauri.core.invoke.bind(tauri.core);

  // The Rust HTTP client uses the same Chrome-style user agent the page
  // sees (Electron's chromeUserAgent), so Spotify/Discord client
  // descriptions and the requests agree.
  const userAgent = installUserAgentOverride();
  try {
    // The Rust parameter is `user_agent` (snake_case): Tauri matches
    // invoke argument names exactly, it does not convert camelCase.
    await invoke('set_user_agent', { user_agent: userAgent });
  } catch (error) {
    warn('could not set the Rust user agent; requests will use the default', error);
  }

  installFetchOverride(invoke, log);
  installXhrOverride(invoke, log);

  // The bridge engine is imported only now, with `browser` in place.
  const dispatchModule = await import('../../web/extension/lib/dispatch');
  const discordModule = await import('../../web/extension/lib/discord');
  const { createCookieWatcher, createDispatcher } = dispatchModule;

  // Sign-in windows, backed by the Rust commands (auth_windows.rs).
  const tabsHost = {
    async open(url: string, provider: string): Promise<number> {
      const id = (await invoke('open_auth_window', { url, provider })) as number;
      return id;
    },
    async list(): Promise<{ id: number; url: string }[]> {
      return (await invoke('list_auth_windows', {})) as { id: number; url: string }[];
    },
    close(id: number): void {
      void invoke('close_auth_window', { id }).catch((error: unknown) =>
        warn(`could not close sign-in window ${id}`, error),
      );
    },
  };

  // Extension pages: /discord.html starts the Discord connect flow in
  // the background (main.ts did the same); /grant.html is a no-op — a
  // desktop app has no per-host permission prompt.
  const onExtensionPage = (path: string): void => {
    if (path.startsWith('/discord.html')) {
      discordModule.connectFromTab(() => {}).catch((error: unknown) => warn('connecting Discord failed', error));
      return;
    }
    if (path.startsWith('/grant.html')) return;
    warn(`no desktop page for ${EXTENSION_ORIGIN}${path}`);
  };

  const shim = installBrowserShim({
    invoke,
    log,
    bridgeVersion: __BRIDGE_VERSION__,
    tabsHost,
    onExtensionPage,
  });

  // Cookie changes arrive from the Rust poller as Tauri events.
  const setCookieBridge = (shim as Record<string, { __setCookieEventBridge: (b: (h: (n: string, d: string) => void) => void) => void }>).__setCookieEventBridge;
  setCookieBridge((handler) => {
    void tauri.event.listen<{ name: string; domain: string }>('bitchord-cookie-changed', (event) => {
      handler(event.payload.name, event.payload.domain);
    });
  });

  // Links: sign-in hosts open a Tauri sign-in window; anything else opens
  // in the system browser (the AccountButton's Google link, Add Account,
  // Spotify/Discord sign-in, external artist/source links).
  installLinkInterceptor(async (url: string) => {
    const provider = providerForUrl(url);
    if (provider) {
      await invoke('open_auth_window', { url, provider });
      return;
    }
    await invoke('open_external', { url });
  }, log);

  // ---- window.bitchordDesktop (preload.ts, minus the taskbar thumbar) ----
  const desktop = {
    platform: 'win32',
    settings: {
      get: () => invoke('desktop_settings_get', {}) as Promise<{ closeToTray: boolean }>,
      set: (change: { closeToTray?: boolean }) =>
        invoke('desktop_settings_set', { change }) as Promise<{ closeToTray: boolean }>,
    },
    paths: {
      root: () => invoke('get_app_root', {}) as Promise<string>,
    },
    downloads: {
      save: async (name: string, extension: string, bytes: Uint8Array) => {
        // The Rust parameter is `bytes_base64` (snake_case): Tauri
        // matches invoke argument names exactly.
        const path = (await invoke('save_download', {
          name,
          extension,
          bytes_base64: toBase64(bytes),
        })) as string | null;
        return path;
      },
      reveal: (path: string | null) => invoke('reveal_download', { path }) as Promise<boolean>,
    },
    config: {
      get: () => invoke('config_get', {}) as Promise<Record<string, unknown>>,
      set: (patch: Record<string, unknown>) => invoke('config_set', { patch }) as Promise<Record<string, unknown>>,
    },
    playback: {
      get: () => invoke('playback_get', {}) as Promise<unknown>,
      set: (state: unknown) => invoke('playback_set', { state }) as Promise<unknown>,
      saveNow: (state: unknown) => {
        void invoke('playback_set', { state }).catch((error: unknown) => warn('could not save playback', error));
      },
      // No updateThumbar / onThumbarAction: the page treats them as
      // optional (desktopPlaybackSync.ts guards on their presence).
    },
    windowControls: {
      minimize: () => {
        void invoke('window_minimize', {}).catch((error: unknown) => warn('minimize failed', error));
      },
      maximize: () => {
        void invoke('window_maximize', {}).catch((error: unknown) => warn('maximize failed', error));
      },
      close: () => {
        void invoke('window_close', {}).catch((error: unknown) => warn('close failed', error));
      },
    },
    window: {
      state: () => invoke('window_state', {}) as Promise<{ maximized: boolean; fullscreen: boolean }>,
      setFullScreen: (on: boolean) => invoke('set_fullscreen', { on }) as Promise<boolean>,
      onStateChange: (callback: (state: { maximized: boolean; fullscreen: boolean }) => void) => {
        let unlisten: (() => void) | undefined;
        void tauri.event
          .listen<{ maximized: boolean; fullscreen: boolean }>('bitchord-window-state', (event) => callback(event.payload))
          .then((stop) => {
            unlisten = stop;
          });
        return () => {
          unlisten?.();
        };
      },
    },
  };
  (window as unknown as { bitchordDesktop: unknown }).bitchordDesktop = desktop;

  // ---- The bridge engine -------------------------------------------------
  function broadcast(event: BridgeEvent): void {
    window.postMessage({ channel: BRIDGE_CHANNEL, direction: 'event', payload: event }, location.origin);
  }

  const capabilities: Capability[] = [
    'yt',
    'yt.auth',
    'yt.stats',
    'addon',
    'lyrics',
    'spotify',
    ...(discordModule.AVAILABLE ? (['discord'] as const) : []),
  ];
  const dispatch = createDispatcher({
    version: __BRIDGE_VERSION__,
    browser: 'chromium',
    capabilities,
    broadcast,
  });

  // Addon methods are served by Rust (addons.rs); the rest by the lib.
  async function handleAddonRequest(request: BridgeRequest): Promise<BridgeResponse> {
    try {
      switch (request.method) {
        case 'addon.fetch': {
          const params = (request as BridgeRequest<'addon.fetch'>).params;
          const result = (await invoke('addon_fetch', {
            url: params.url,
            method: params.method,
            headers: params.headers,
            body: params.body,
            bodyEncoding: params.bodyEncoding,
            auth: params.auth ?? false,
          })) as Record<string, unknown>;
          return okResponse<'addon.fetch'>(request.id, result as never);
        }
        case 'addon.checkAuth': {
          const params = (request as BridgeRequest<'addon.checkAuth'>).params;
          const state = (await invoke('addon_check_auth', { url: params.url })) as Record<string, unknown>;
          return okResponse<'addon.checkAuth'>(request.id, state as never);
        }
        case 'addon.loadSources': {
          const result = (await invoke('addon_load_sources', {})) as { sources: unknown[] | null };
          return okResponse<'addon.loadSources'>(request.id, result);
        }
        case 'addon.saveSources': {
          const params = (request as BridgeRequest<'addon.saveSources'>).params;
          await invoke('addon_save_sources', { sources: params.sources });
          return okResponse<'addon.saveSources'>(request.id, {});
        }
        default:
          return errorResponse(request.id, 'unsupported', `${request.method} isn't available in this version of the app.`);
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const code = message.startsWith('unauthenticated:')
        ? 'unauthenticated'
        : message.startsWith('network:')
        ? 'network'
        : 'internal';
      return errorResponse(request.id, code as never, message);
    }
  }

  window.addEventListener('message', (event: MessageEvent) => {
    if (event.source !== window || event.origin !== location.origin) return;
    if (!isBridgeRequest(event.data)) return;
    const request = event.data as BridgeRequest;
    const serve = request.method.startsWith('addon.') ? handleAddonRequest(request) : dispatch(request);
    serve
      .then((response) => {
        if (response) window.postMessage(response, location.origin);
      })
      .catch((error: unknown) => window.postMessage(errorResponse(request.id, 'internal', String(error)), location.origin));
  });

  // A sign-in or sign-out in a sign-in window: re-read the accounts.
  const onCookie = createCookieWatcher(broadcast);
  (shim.cookies as { onChanged: { addListener: (l: (info: { cookie: unknown }) => void) => void } }).onChanged.addListener(
    ({ cookie }) => onCookie(cookie as never),
  );

  // Discord presence state changes are pushed to the page.
  discordModule.onDiscordState((data: unknown) => broadcast({ event: 'discord.state', data: data as never }));
  (shim.storage as { onChanged: { addListener: (l: (changes: Record<string, unknown>) => void) => void } }).onChanged.addListener(
    (changes) => {
      if (!Object.keys(changes).some((key) => key.startsWith('discord.'))) return;
      void discordModule
        .discordState()
        .then((data: unknown) => broadcast({ event: 'discord.state', data: data as never }))
        .catch((error: unknown) => warn('reading the Discord state failed', error));
    },
  );

  log(`BitChord bridge ${__BRIDGE_VERSION__} ready (Tauri, capabilities: ${capabilities.join(', ')}).`);
}

init().catch((error: unknown) => {
  console.error('[BitChord] the init script failed:', error);
});
