import { BaseDirectory, exists, readBinaryFile, readDir, readTextFile } from '@tauri-apps/api/fs';
import { invoke } from '@tauri-apps/api/tauri';
import { info, error as logError } from 'tauri-plugin-log-api';
import * as builtinServices from './services/translate';
import { invoke_plugin } from './utils/invoke_plugin';
import detect from './utils/lang_detect';
import { initEnv } from './utils/env';
import { initStore, store } from './utils/store';
import { executeBridgeAction } from './utils/bridge_runtime.mjs';
import zhCN from './i18n/locales/zh_CN.json';

const iconDataUrlCache = new Map();

function mimeTypeForPath(filePath) {
    const lower = String(filePath || '').toLowerCase();
    if (lower.endsWith('.svg')) return 'image/svg+xml';
    if (lower.endsWith('.jpg') || lower.endsWith('.jpeg')) return 'image/jpeg';
    if (lower.endsWith('.webp')) return 'image/webp';
    if (lower.endsWith('.ico')) return 'image/x-icon';
    return 'image/png';
}

function bytesToBase64(bytes) {
    let binary = '';
    const chunkSize = 0x8000;
    for (let i = 0; i < bytes.length; i += chunkSize) {
        const slice = bytes.subarray(i, i + chunkSize);
        binary += String.fromCharCode(...slice);
    }
    return btoa(binary);
}

async function resolveBuiltinIcon(name, infoObj) {
    const iconPath = infoObj?.icon;
    if (!iconPath) return '';
    const cacheKey = `builtin:${iconPath}`;
    if (iconDataUrlCache.has(cacheKey)) {
        return iconDataUrlCache.get(cacheKey);
    }
    try {
        const res = await fetch(`/${iconPath.replace(/^\/+/, '')}`);
        if (!res.ok) return '';
        const buffer = await res.arrayBuffer();
        const dataUrl = `data:${mimeTypeForPath(iconPath)};base64,${bytesToBase64(new Uint8Array(buffer))}`;
        iconDataUrlCache.set(cacheKey, dataUrl);
        return dataUrl;
    } catch {
        return '';
    }
}

async function resolvePluginIcon(pluginName, pluginInfo) {
    if (!pluginInfo?.icon) return '';
    const cacheKey = `plugin:${pluginName}:${pluginInfo.icon}`;
    if (iconDataUrlCache.has(cacheKey)) {
        return iconDataUrlCache.get(cacheKey);
    }
    try {
        const bytes = await readBinaryFile(`plugins/translate/${pluginName}/${pluginInfo.icon}`, {
            dir: BaseDirectory.AppConfig,
        });
        const dataUrl = `data:${mimeTypeForPath(pluginInfo.icon)};base64,${bytesToBase64(new Uint8Array(bytes))}`;
        iconDataUrlCache.set(cacheKey, dataUrl);
        return dataUrl;
    } catch {
        return '';
    }
}

async function loadTranslatePlugins() {
    const pluginMap = {};
    if (!(await exists('plugins/translate', { dir: BaseDirectory.AppConfig }))) {
        return pluginMap;
    }
    const entries = await readDir('plugins/translate', { dir: BaseDirectory.AppConfig });
    for (const entry of entries) {
        if (!entry?.name || !entry.name.startsWith('plugin')) continue;
        try {
            const raw = await readTextFile(`plugins/translate/${entry.name}/info.json`, {
                dir: BaseDirectory.AppConfig,
            });
            pluginMap[entry.name] = JSON.parse(raw);
        } catch {
            // Skip malformed plugin directories.
        }
    }
    return pluginMap;
}

function translateTitle(name) {
    return zhCN?.translation?.services?.translate?.[name]?.title || name;
}

const bridgeDeps = {
    reloadStore: async () => {
        await store.load();
    },
    getConfig: async (key) => await store.get(key),
    loadPlugins: loadTranslatePlugins,
    builtinServices,
    translateTitle,
    resolveBuiltinIcon,
    resolvePluginIcon,
    invokePlugin: invoke_plugin,
    detectLanguage: detect,
};

async function handleTask(task) {
    const { id, action, payload } = task || {};
    if (!id) return;
    void info(`[pot-daemon-bridge] handling ${action} (${id})`);
    try {
        const data = await executeBridgeAction({ action, payload, deps: bridgeDeps });
        void info(`[pot-daemon-bridge] completed ${action} (${id})`);
        await invoke('bridge_respond', { id, ok: true, data, errorMessage: null });
    } catch (err) {
        const message = err instanceof Error ? err.message : String(err);
        void logError(`[pot-daemon-bridge] ${action} failed: ${message}`);
        await invoke('bridge_respond', { id, ok: false, data: null, errorMessage: message });
    }
}

async function startDaemonBridge() {
    await initStore();
    await initEnv().catch(() => {});
    await store.load().catch(() => {});

    await invoke('bridge_ready');
    void info('[pot-daemon-bridge] ready');

    // Instant Condvar-backed pull loop: zero CPU when idle, works reliably in hidden WebView2 windows.
    while (true) {
        try {
            const task = await invoke('bridge_next');
            if (task && task.id) {
                void handleTask(task);
            }
        } catch (err) {
            void logError(`[pot-daemon-bridge] poll error: ${err}`);
            await new Promise((r) => setTimeout(r, 300));
        }
    }
}

startDaemonBridge().catch((err) => {
    void logError(`[pot-daemon-bridge] init failed: ${err}`);
    console.error('[pot-daemon-bridge] failed to initialize:', err);
});
