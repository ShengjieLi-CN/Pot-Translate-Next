export function resolveTargetLanguageName(to, detect, languageMap = {}) {
    if (!to) return 'Simplified Chinese';
    if (to === 'Auto' && detect && languageMap[detect]) {
        return languageMap[detect];
    }
    return to;
}

export function resolveSourceLanguageName(from, detect, languageMap = {}) {
    if (!from || from === 'Auto' || from === 'auto') {
        if (detect && languageMap[detect] && languageMap[detect] !== 'Auto') {
            return languageMap[detect];
        }
        return 'source language';
    }
    return from;
}

export function buildLocalAiMessages({
    text,
    from,
    to,
    detect,
    promptProfile = 'hy_mt',
    customPromptList = null,
    useCustomPrompt = false,
    languageMap = {},
}) {
    const sourceText = String(text ?? '');
    const targetName = resolveTargetLanguageName(to, detect, languageMap);
    const sourceName = resolveSourceLanguageName(from, detect, languageMap);
    const detectedName = (detect && languageMap[detect]) || sourceName;

    if (useCustomPrompt && Array.isArray(customPromptList) && customPromptList.length > 0) {
        return customPromptList.map((item) => ({
            role: item.role,
            content: String(item.content ?? '')
                .replaceAll('$text', sourceText)
                .replaceAll('$from', sourceName)
                .replaceAll('$to', targetName)
                .replaceAll('$detect', detectedName),
        }));
    }

    switch (promptProfile) {
        case 'translategemma': {
            const fromLabel = sourceName === 'source language' ? 'the original language' : sourceName;
            return [
                {
                    role: 'user',
                    content: `You are a professional ${fromLabel} to ${targetName} translator. Your goal is to accurately convey the meaning and nuances of the original text while adhering to ${targetName} grammar, vocabulary, and cultural sensitivities. Preserve formatting, equations, code, and proper nouns. Produce only the ${targetName} translation, without any additional explanations or commentary.\n\n${sourceText}`,
                },
            ];
        }
        case 'seed_x': {
            const fromLabel = sourceName === 'source language' ? '' : `${sourceName} `;
            return [
                {
                    role: 'user',
                    content: `Translate the following ${fromLabel}text into ${targetName} naturally and accurately. Preserve proper nouns, numbers, and formatting. Output only the translation without explanation:\n\n${sourceText}`,
                },
            ];
        }
        case 'hy_mt': {
            const fromClause = sourceName === 'source language' ? '' : `from ${sourceName} `;
            return [
                {
                    role: 'user',
                    content: `Translate the following segment ${fromClause}into ${targetName}, without additional explanation.\n\n${sourceText}`,
                },
            ];
        }
        default: {
            return [
                {
                    role: 'system',
                    content:
                        'You are a professional translation engine. Translate the text accurately, naturally, and fluently into the target language. Preserve formatting, code, equations, and proper nouns. Output only the translation without any explanation.',
                },
                {
                    role: 'user',
                    content: `Translate into ${targetName}:\n"""\n${sourceText}\n"""`,
                },
            ];
        }
    }
}

export function formatBytes(bytes) {
    const value = Number(bytes);
    if (!Number.isFinite(value) || value <= 0) return '0 B';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    const idx = Math.min(units.length - 1, Math.floor(Math.log(value) / Math.log(1024)));
    const scaled = value / 1024 ** idx;
    return `${scaled >= 100 || idx === 0 ? Math.round(scaled) : scaled.toFixed(1)} ${units[idx]}`;
}

export function formatIdleTimeoutLabel(seconds) {
    const secs = Number(seconds);
    if (!Number.isFinite(secs) || secs <= 0) return '常驻不自动卸载';
    const mins = Math.round(secs / 60);
    return `${mins} 分钟空闲自动释放`;
}
