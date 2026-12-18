import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import {
    buildLocalAiMessages,
    formatBytes,
    formatIdleTimeoutLabel,
} from '../src/utils/local_ai_prompt.mjs';
import { selectionServiceConfig } from '../src/utils/selection_translation.mjs';
import { screenshotServiceConfig } from '../src/utils/screenshot_translation.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));

test('buildLocalAiMessages builds specialized prompts for hy_mt, translategemma, and seed_x', () => {
    const hyMt = buildLocalAiMessages({
        text: 'Hello world',
        from: 'English',
        to: 'Simplified Chinese',
        promptProfile: 'hy_mt',
    });
    assert.equal(hyMt.length, 1);
    assert.match(hyMt[0].content, /English/);
    assert.match(hyMt[0].content, /Simplified Chinese/);
    assert.match(hyMt[0].content, /Hello world/);

    const gemma = buildLocalAiMessages({
        text: 'Bonjour',
        from: 'Auto',
        detect: 'fr',
        to: 'Simplified Chinese',
        promptProfile: 'translategemma',
        languageMap: { fr: 'French' },
    });
    assert.equal(gemma.length, 1);
    assert.match(gemma[0].content, /French to Simplified Chinese translator/);

    const seedX = buildLocalAiMessages({
        text: 'Attention is all you need.',
        from: 'English',
        to: 'Simplified Chinese',
        promptProfile: 'seed_x',
    });
    assert.equal(seedX.length, 1);
    assert.match(seedX[0].content, /Translate the following English text into Simplified Chinese/);
});

test('selection and screenshot service configs inject isolated prompts for local_ai', () => {
    const original = { backend: 'vulkan', modelId: 'translategemma-4b-q4', useCustomPrompt: false };
    const sel = selectionServiceConfig('local_ai', original);
    assert.equal(sel._forceCustomPrompt, true);
    assert.equal(sel.promptList.length, 2);
    assert.equal(original.promptList, undefined);

    const shot = screenshotServiceConfig('local_ai', original, 'RNA structure prediction');
    assert.equal(shot._forceCustomPrompt, true);
    assert.match(shot.promptList[0].content, /RNA structure prediction/);

    const msgs = buildLocalAiMessages({
        text: 'Sample',
        from: 'English',
        to: 'Simplified Chinese',
        promptProfile: 'translategemma',
        customPromptList: sel.promptList,
        useCustomPrompt: sel._forceCustomPrompt,
    });
    assert.equal(msgs.length, 2);
    assert.equal(msgs[0].role, 'system');
    assert.match(msgs[1].content, /Sample/);
});

test('formatBytes and formatIdleTimeoutLabel format human-readable values', () => {
    assert.equal(formatBytes(0), '0 B');
    assert.equal(formatBytes(1536), '1.5 KB');
    assert.equal(formatBytes(2.6 * 1024 ** 3), '2.6 GB');
    assert.equal(formatIdleTimeoutLabel(300), '5 分钟空闲自动释放');
    assert.equal(formatIdleTimeoutLabel(0), '常驻不自动卸载');
});

test('local_ai catalog enforces <= 7B specialized translation models and dual mirrors', () => {
    const catalogPath = path.resolve(__dirname, '../src-tauri/local_ai/catalog.json');
    const catalog = JSON.parse(fs.readFileSync(catalogPath, 'utf8'));
    assert.ok(catalog.models.length >= 6);
    for (const model of catalog.models) {
        assert.ok(model.params_b <= 7, `expected ${model.id} <= 7B, got ${model.params_b}`);
        assert.ok(model.modelscope_url.startsWith('https://modelscope.cn/'));
        assert.ok(model.hf_mirror_url.startsWith('https://hf-mirror.com/'));
    }
});
