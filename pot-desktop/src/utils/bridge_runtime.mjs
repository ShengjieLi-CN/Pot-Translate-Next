const DEFAULT_TRANSLATE_SERVICES = ['deepl', 'bing', 'lingva', 'yandex', 'google', 'ecdict'];
const DICTIONARY_SERVICES = new Set(['ecdict', 'bing_dict', 'cambridge_dict']);

export function getServiceName(serviceInstanceKey) {
    return String(serviceInstanceKey ?? '').split('@')[0];
}

export function isPluginService(serviceInstanceKey) {
    return getServiceName(serviceInstanceKey).startsWith('plugin');
}

export function isDictionaryService(serviceInstanceKey) {
    return DICTIONARY_SERVICES.has(getServiceName(serviceInstanceKey));
}

export function normalizeTranslationOutput(raw) {
    if (typeof raw === 'string') {
        return raw.trim();
    }
    if (raw && typeof raw === 'object') {
        if (Array.isArray(raw.explanations) && raw.explanations.length > 0) {
            for (const item of raw.explanations) {
                if (Array.isArray(item?.explains)) {
                    const candidate = item.explains.find((x) => typeof x === 'string' && x.trim() !== '');
                    if (candidate) {
                        return candidate.trim();
                    }
                }
            }
        }
        if (typeof raw.translation === 'string') {
            return raw.translation.trim();
        }
        if (typeof raw.text === 'string') {
            return raw.text.trim();
        }
    }
    return '';
}

export async function buildServiceList({
    serviceKeys,
    configMap = {},
    builtinServices = {},
    pluginMap = {},
    translateTitle = (name) => name,
    resolveBuiltinIcon = async () => '',
    resolvePluginIcon = async () => '',
}) {
    const keys = Array.isArray(serviceKeys) && serviceKeys.length > 0 ? serviceKeys : DEFAULT_TRANSLATE_SERVICES;
    const services = [];

    for (const key of keys) {
        const name = getServiceName(key);
        const config = configMap[key] ?? {};
        const enabled = config.enable !== false;
        const customName = typeof config.instanceName === 'string' ? config.instanceName.trim() : '';

        if (isPluginService(key)) {
            const pluginInfo = pluginMap[name];
            if (!pluginInfo) continue;
            const icon = await resolvePluginIcon(name, pluginInfo);
            const languages = pluginInfo.language && typeof pluginInfo.language === 'object'
                ? Object.keys(pluginInfo.language)
                : [];
            services.push({
                key,
                name,
                title: customName || pluginInfo.display || name,
                customName,
                sourceType: 'plugin',
                enabled,
                isDictionary: false,
                icon: icon || '',
                languages,
            });
        } else {
            const service = builtinServices[name];
            if (!service) continue;
            const icon = await resolveBuiltinIcon(name, service.info);
            const languages = service.Language && typeof service.Language === 'object'
                ? Object.keys(service.Language)
                : [];
            services.push({
                key,
                name,
                title: customName || translateTitle(name) || name,
                customName,
                sourceType: 'builtin',
                enabled,
                isDictionary: DICTIONARY_SERVICES.has(name),
                icon: icon || '',
                languages,
            });
        }
    }

    return services;
}

function resolveLanguageMapping(languageMap, from, to, detectedLanguage) {
    if (!languageMap || typeof languageMap !== 'object') {
        throw new Error('该翻译服务缺少语言映射配置');
    }
    let effectiveFrom = from || 'auto';
    if (!(effectiveFrom in languageMap)) {
        if (effectiveFrom === 'auto' && detectedLanguage && detectedLanguage in languageMap) {
            effectiveFrom = detectedLanguage;
        } else {
            throw new Error(`当前翻译服务不支持源语言: ${effectiveFrom}`);
        }
    }
    if (!(to in languageMap)) {
        throw new Error(`当前翻译服务不支持目标语言: ${to}`);
    }
    return {
        fromKey: effectiveFrom,
        toKey: to,
        fromCode: languageMap[effectiveFrom],
        toCode: languageMap[to],
    };
}

async function runSingleTranslation({
    text,
    from,
    to,
    detectedLanguage,
    serviceKey,
    serviceConfig,
    builtinServices,
    pluginMap,
    invokePlugin,
}) {
    const trimmed = String(text ?? '').trim();
    if (!trimmed) {
        return '';
    }

    const serviceName = getServiceName(serviceKey);
    const configCopy = { ...(serviceConfig ?? {}) };
    let streamedResult = '';
    const setResult = (value) => {
        if (typeof value === 'string') {
            streamedResult = value;
        }
    };

    let rawResult;
    if (isPluginService(serviceKey)) {
        const pluginInfo = pluginMap[serviceName];
        if (!pluginInfo) {
            throw new Error(`未找到翻译插件: ${serviceName}`);
        }
        const mapping = resolveLanguageMapping(pluginInfo.language, from, to, detectedLanguage);
        configCopy.enable = 'true';
        const [func, utils] = await invokePlugin('translate', serviceName);
        rawResult = await func(trimmed, mapping.fromCode, mapping.toCode, {
            config: configCopy,
            detect: detectedLanguage || mapping.fromKey,
            setResult,
            utils,
        });
    } else {
        const service = builtinServices[serviceName];
        if (!service || typeof service.translate !== 'function') {
            throw new Error(`未找到内置翻译服务: ${serviceName}`);
        }
        const mapping = resolveLanguageMapping(service.Language, from, to, detectedLanguage);
        rawResult = await service.translate(trimmed, mapping.fromCode, mapping.toCode, {
            config: configCopy,
            detect: detectedLanguage || mapping.fromKey,
            setResult,
        });
    }

    let normalized = normalizeTranslationOutput(rawResult);
    if (!normalized && streamedResult) {
        normalized = streamedResult.replace(/_$/, '').trim();
    }
    if (!normalized) {
        throw new Error('翻译服务返回了空结果');
    }
    return normalized;
}

export async function executeBridgeAction({ action, payload = {}, deps }) {
    const {
        reloadStore,
        getConfig,
        loadPlugins,
        builtinServices,
        translateTitle,
        resolveBuiltinIcon,
        resolvePluginIcon,
        invokePlugin,
        detectLanguage,
    } = deps;

    if (reloadStore) {
        await reloadStore();
    }

    if (action === 'services') {
        const serviceKeys = (await getConfig('translate_service_list')) ?? DEFAULT_TRANSLATE_SERVICES;
        const defaultTargetLanguage = (await getConfig('translate_target_language')) ?? 'zh_cn';
        const secondLanguage = (await getConfig('translate_second_language')) ?? 'en';
        const detectEngine = (await getConfig('translate_detect_engine')) ?? 'baidu';
        const pluginMap = (await loadPlugins()) ?? {};
        const configMap = {};
        for (const key of serviceKeys) {
            configMap[key] = (await getConfig(key)) ?? {};
        }
        const services = await buildServiceList({
            serviceKeys,
            configMap,
            builtinServices,
            pluginMap,
            translateTitle,
            resolveBuiltinIcon,
            resolvePluginIcon,
        });
        return {
            services,
            defaultTargetLanguage,
            secondLanguage,
            detectEngine,
        };
    }

    if (action === 'detect') {
        const text = String(payload.text ?? '').trim();
        if (!text) {
            return { language: 'en' };
        }
        const language = await detectLanguage(text);
        return { language: language || 'en' };
    }

    if (action === 'translate') {
        const serviceKeys = (await getConfig('translate_service_list')) ?? DEFAULT_TRANSLATE_SERVICES;
        const pluginMap = (await loadPlugins()) ?? {};

        let serviceKey = payload.service;
        if (!serviceKey) {
            for (const key of serviceKeys) {
                const cfg = (await getConfig(key)) ?? {};
                if (cfg.enable !== false && !isDictionaryService(key)) {
                    serviceKey = key;
                    break;
                }
            }
        }
        if (!serviceKey) {
            throw new Error('Pot-Translate-Next 中未配置可用的翻译服务');
        }

        const serviceConfig = (await getConfig(serviceKey)) ?? {};
        const from = payload.from || 'auto';
        const to = payload.to || (await getConfig('translate_target_language')) || 'zh_cn';

        const isBatch = Array.isArray(payload.texts);
        const sampleText = isBatch
            ? payload.texts.find((item) => typeof item === 'string' && item.trim() !== '') || ''
            : String(payload.text ?? '').trim();

        let detected = payload.detect || '';
        if (!detected && from === 'auto' && sampleText) {
            try {
                detected = await detectLanguage(sampleText.slice(0, 500));
            } catch {
                detected = 'en';
            }
        }

        if (isBatch) {
            const items = payload.texts.slice(0, 50);
            const results = new Array(items.length).fill('');
            const concurrency = Math.max(1, Math.min(4, Number(payload.concurrency) || 3));
            let cursor = 0;
            const worker = async () => {
                while (cursor < items.length) {
                    const index = cursor++;
                    const itemText = items[index];
                    if (typeof itemText !== 'string' || !itemText.trim()) {
                        results[index] = '';
                        continue;
                    }
                    results[index] = await runSingleTranslation({
                        text: itemText,
                        from,
                        to,
                        detectedLanguage: detected,
                        serviceKey,
                        serviceConfig,
                        builtinServices,
                        pluginMap,
                        invokePlugin,
                    });
                }
            };
            await Promise.all(Array.from({ length: Math.min(concurrency, items.length) }, worker));
            return {
                translations: results,
                detected: detected || (from === 'auto' ? 'en' : from),
                service: serviceKey,
            };
        }

        const translation = await runSingleTranslation({
            text: sampleText,
            from,
            to,
            detectedLanguage: detected,
            serviceKey,
            serviceConfig,
            builtinServices,
            pluginMap,
            invokePlugin,
        });
        return {
            translation,
            detected: detected || (from === 'auto' ? 'en' : from),
            service: serviceKey,
        };
    }

    throw new Error(`Unsupported bridge action: ${action}`);
}
