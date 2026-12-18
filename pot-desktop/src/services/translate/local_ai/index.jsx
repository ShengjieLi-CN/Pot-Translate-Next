import { invoke } from '@tauri-apps/api/tauri';
import { Ollama } from 'ollama/browser';
import { Language } from './info';
import { buildLocalAiMessages } from '../../../utils/local_ai_prompt.mjs';

export async function translate(text, from, to, options = {}) {
    const { config = {}, setResult, detect } = options;

    const backend = config.backend || 'vulkan';
    const stream = config.stream !== false;
    const idleTimeoutSecs = Number.isFinite(Number(config.idleTimeoutSecs))
        ? Number(config.idleTimeoutSecs)
        : 300;
    const ollamaEndpoint = config.ollamaEndpoint || 'http://127.0.0.1:11434';

    if (backend === 'ollama' && !config.ollamaModel) {
        throw new Error('请先在「本地 AI 翻译」配置中选择本机 Ollama 模型。');
    }
    if (backend !== 'ollama' && (!config.modelPath || !config.modelId)) {
        throw new Error('尚未部署本地模型，请打开「本地 AI 翻译」配置页完成硬件检测并一键下载或导入 GGUF 模型。');
    }

    if (setResult) {
        setResult('正在准备本地 AI 引擎...');
    }

    const endpointInfo = await invoke('local_ai_ensure_running', {
        request: {
            backend,
            model_id: config.modelId || config.ollamaModel || 'local-ai',
            model_path: config.modelPath || null,
            ollama_endpoint: ollamaEndpoint,
            ollama_model: config.ollamaModel || null,
            idle_timeout_secs: idleTimeoutSecs,
            config: {
                n_gpu_layers: backend === 'cpu' ? 0 : 99,
                ctx_size: 4096,
                parallel: 2,
                threads: null,
            },
        },
    });

    // When invoked via selection or screenshot translation, promptList is passed directly on config.
    const hasInjectedPrompt = Boolean(config._forceCustomPrompt && Array.isArray(config.promptList));
    const useCustomPrompt = Boolean(config.useCustomPrompt) || hasInjectedPrompt;

    const messages = buildLocalAiMessages({
        text,
        from,
        to,
        detect,
        promptProfile: config.promptProfile || 'hy_mt',
        customPromptList: config.promptList,
        useCustomPrompt,
        languageMap: Language,
    });

    if (endpointInfo.backend === 'ollama') {
        const ollama = new Ollama({ host: endpointInfo.endpoint });
        const response = await ollama.chat({
            model: endpointInfo.model_name,
            messages,
            stream,
            options: {
                temperature: config.temperature ?? 0.2,
                top_p: config.topP ?? 0.9,
            },
        });
        if (stream) {
            let target = '';
            for await (const part of response) {
                target += part?.message?.content || '';
                if (setResult) {
                    setResult(target + '_');
                } else {
                    ollama.abort();
                    return '[STREAM]';
                }
            }
            const finalResult = target.trim();
            if (setResult) setResult(finalResult);
            return finalResult;
        }
        return String(response?.message?.content || '').trim();
    }

    const url = `${endpointInfo.endpoint.replace(/\/$/, '')}/v1/chat/completions`;
    const body = {
        model: endpointInfo.model_name,
        messages,
        stream,
        temperature: config.temperature ?? 0.2,
        top_p: config.topP ?? 0.9,
    };

    const controller = new AbortController();
    const res = await window.fetch(url, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
        signal: controller.signal,
    });

    if (!res.ok) {
        const detail = await res.text().catch(() => '');
        throw new Error(`本地 AI 推理请求失败（HTTP ${res.status}）${detail ? `：${detail}` : ''}`);
    }

    if (stream && res.body) {
        let target = '';
        let buffer = '';
        const reader = res.body.getReader();
        const decoder = new TextDecoder();
        try {
            while (true) {
                const { done, value } = await reader.read();
                if (done) {
                    const finalResult = target.trim();
                    if (setResult) setResult(finalResult);
                    return finalResult;
                }
                buffer += decoder.decode(value, { stream: true });
                const lines = buffer.split(/\r?\n/);
                buffer = lines.pop() ?? '';
                for (const rawLine of lines) {
                    const line = rawLine.trim();
                    if (!line || !line.startsWith('data:')) continue;
                    const payload = line.slice(5).trim();
                    if (payload === '[DONE]') {
                        const finalResult = target.trim();
                        if (setResult) setResult(finalResult);
                        return finalResult;
                    }
                    try {
                        const parsed = JSON.parse(payload);
                        const delta = parsed?.choices?.[0]?.delta?.content;
                        if (delta) {
                            target += delta;
                            if (setResult) {
                                setResult(target + '_');
                            } else {
                                controller.abort();
                                return '[STREAM]';
                            }
                        }
                    } catch {
                        // Ignore incomplete JSON frames split across chunks
                    }
                }
            }
        } finally {
            reader.releaseLock();
        }
    }

    const data = await res.json();
    const content = data?.choices?.[0]?.message?.content;
    if (typeof content !== 'string') {
        throw new Error('本地 AI 返回格式异常。');
    }
    return content.trim();
}

export * from './Config';
export * from './info';
