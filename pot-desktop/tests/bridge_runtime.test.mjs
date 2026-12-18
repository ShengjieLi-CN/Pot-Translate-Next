import test from 'node:test';
import assert from 'node:assert/strict';
import {
    buildServiceList,
    executeBridgeAction,
    normalizeTranslationOutput,
} from '../src/utils/bridge_runtime.mjs';

test('normalizeTranslationOutput handles plain strings and single-word dictionary results', () => {
    assert.equal(normalizeTranslationOutput('  你好世界  '), '你好世界');
    assert.equal(
        normalizeTranslationOutput({
            pronunciations: [{ symbol: '/ˈsetɪŋz/' }],
            explanations: [{ trait: '名词', explains: ['设置', '环境'] }],
        }),
        '设置'
    );
    assert.equal(normalizeTranslationOutput({}), '');
});

test('buildServiceList preserves Pot 服务设置 order, custom instance names, plugins, and enabled flags', async () => {
    const services = await buildServiceList({
        serviceKeys: ['plugin.com.siliconflow@inst1', 'google', 'ecdict', 'openai@disabled'],
        configMap: {
            'plugin.com.siliconflow@inst1': { instanceName: 'THUDM/GLM-4-32B-0414', enable: true },
            google: { enable: true },
            ecdict: { enable: true },
            'openai@disabled': { instanceName: 'My OpenAI', enable: false },
        },
        builtinServices: {
            google: { info: { icon: 'logo/google.svg' }, Language: { auto: 'auto', en: 'en', zh_cn: 'zh-CN' } },
            ecdict: { info: { icon: 'logo/ecdict.png' }, Language: { en: 'en', zh_cn: 'zh' } },
            openai: { info: { icon: 'logo/openai.svg' }, Language: { auto: 'auto', en: 'English', zh_cn: 'Chinese' } },
        },
        pluginMap: {
            'plugin.com.siliconflow': {
                display: '硅基流动',
                icon: 'siliconflow.svg',
                language: { auto: 'auto', en: 'English', zh_cn: 'Chinese' },
            },
        },
        translateTitle: (name) => ({ google: '谷歌翻译', ecdict: 'ECDict(在线)', openai: 'OpenAI' }[name]),
        resolveBuiltinIcon: async (name) => `data:image/svg+xml;base64,${name}`,
        resolvePluginIcon: async (name) => `data:image/svg+xml;base64,${name}`,
    });

    assert.equal(services.length, 4);
    assert.equal(services[0].title, 'THUDM/GLM-4-32B-0414');
    assert.equal(services[0].sourceType, 'plugin');
    assert.equal(services[0].enabled, true);
    assert.equal(services[0].icon, 'data:image/svg+xml;base64,plugin.com.siliconflow');
    assert.equal(services[1].title, '谷歌翻译');
    assert.equal(services[2].isDictionary, true);
    assert.equal(services[3].enabled, false);
});

test('executeBridgeAction services, detect, and batch/single translate work with builtin and plugin services', async () => {
    let reloads = 0;
    const storeData = {
        translate_service_list: ['google', 'plugin.com.custom@1'],
        translate_target_language: 'zh_cn',
        translate_second_language: 'en',
        translate_detect_engine: 'local',
        google: { enable: true },
        'plugin.com.custom@1': { enable: true, apiKey: 'secret' },
    };

    const deps = {
        reloadStore: async () => {
            reloads += 1;
        },
        getConfig: async (key) => storeData[key],
        loadPlugins: async () => ({
            'plugin.com.custom': {
                display: '自定义插件',
                language: { en: 'EN', zh_cn: 'ZH' },
            },
        }),
        builtinServices: {
            google: {
                info: { icon: 'logo/google.svg' },
                Language: { auto: 'auto', en: 'en', zh_cn: 'zh-CN' },
                translate: async (text, from, to) => `[google:${from}->${to}] ${text}`,
            },
        },
        translateTitle: () => '谷歌翻译',
        resolveBuiltinIcon: async () => '',
        resolvePluginIcon: async () => '',
        invokePlugin: async () => [
            async (text, from, to, { config, setResult }) => {
                assert.equal(config.enable, 'true');
                assert.equal(config.apiKey, 'secret');
                setResult(`[plugin:${from}->${to}] ${text}_`);
                return '';
            },
            { mockUtil: true },
        ],
        detectLanguage: async (text) => (/[\u4e00-\u9fff]/.test(text) ? 'zh_cn' : 'en'),
    };

    const servicesRes = await executeBridgeAction({ action: 'services', deps });
    assert.equal(reloads, 1);
    assert.equal(servicesRes.services.length, 2);
    assert.equal(servicesRes.defaultTargetLanguage, 'zh_cn');

    const detectRes = await executeBridgeAction({
        action: 'detect',
        payload: { text: 'Hello world' },
        deps,
    });
    assert.equal(detectRes.language, 'en');

    const singleRes = await executeBridgeAction({
        action: 'translate',
        payload: { text: 'Hello', from: 'auto', to: 'zh_cn', service: 'google' },
        deps,
    });
    assert.equal(singleRes.translation, '[google:auto->zh-CN] Hello');
    assert.equal(singleRes.detected, 'en');

    // Plugin without 'auto' falls back to detected language and cleans streaming '_'
    const pluginBatchRes = await executeBridgeAction({
        action: 'translate',
        payload: { texts: ['Hello', 'World'], from: 'auto', to: 'zh_cn', service: 'plugin.com.custom@1' },
        deps,
    });
    assert.deepEqual(pluginBatchRes.translations, ['[plugin:EN->ZH] Hello', '[plugin:EN->ZH] World']);
    assert.equal(pluginBatchRes.detected, 'en');
});
