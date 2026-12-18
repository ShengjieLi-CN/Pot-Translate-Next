import React, { useEffect, useMemo, useState } from 'react';
import {
    Button,
    Card,
    CardBody,
    Chip,
    Divider,
    Input,
    Progress,
    Select,
    SelectItem,
    Spinner,
    Switch,
    Textarea,
} from '@nextui-org/react';
import { open as openDialog } from '@tauri-apps/api/dialog';
import { listen } from '@tauri-apps/api/event';
import { invoke } from '@tauri-apps/api/tauri';
import toast, { Toaster } from 'react-hot-toast';
import { useConfig, useToastStyle } from '../../../hooks';
import { formatBytes } from '../../../utils/local_ai_prompt.mjs';
import { INSTANCE_NAME_CONFIG_KEY } from '../../../utils/service_instance';
import { Language, translate } from './index';

const DEFAULT_PROMPT_LIST = [
    {
        role: 'system',
        content:
            'You are a professional translation engine. Translate the text accurately, naturally, and fluently into $to. Output only the translation without explanation.',
    },
    {
        role: 'user',
        content: 'Translate into $to:\n"""\n$text\n"""',
    },
];

const FIT_BADGE_MAP = {
    best: { label: '最佳推荐', color: 'primary' },
    alternative: { label: '同级备选', color: 'secondary' },
    fallback: { label: '轻量兼容', color: 'default' },
};

const IDLE_TIMEOUT_OPTIONS = [
    { key: '180', label: '3 分钟空闲自动卸载' },
    { key: '300', label: '5 分钟空闲自动卸载（默认）' },
    { key: '600', label: '10 分钟空闲自动卸载' },
    { key: '1800', label: '30 分钟空闲自动卸载' },
    { key: '0', label: '常驻显存（仅手动或退出释放）' },
];

export function Config({ instanceKey, updateServiceList, onClose }) {
    const toastStyle = useToastStyle();
    const [serviceConfig, setServiceConfig] = useConfig(
        instanceKey,
        {
            [INSTANCE_NAME_CONFIG_KEY]: '本地 AI 翻译',
            enable: true,
            stream: true,
            backend: '',
            modelId: '',
            modelPath: '',
            promptProfile: 'hy_mt',
            temperature: 0.2,
            topP: 0.9,
            idleTimeoutSecs: 300,
            ollamaEndpoint: 'http://127.0.0.1:11434',
            ollamaModel: '',
            useCustomPrompt: false,
            promptList: DEFAULT_PROMPT_LIST,
        },
        { sync: false }
    );

    const [hardwareReport, setHardwareReport] = useState(null);
    const [probing, setProbing] = useState(false);
    const [stateSnapshot, setStateSnapshot] = useState(null);
    const [catalog, setCatalog] = useState(null);
    const [downloads, setDownloads] = useState({});
    const [runtimeInstall, setRuntimeInstall] = useState(null);
    const [showAdvanced, setShowAdvanced] = useState(false);
    const [isTesting, setIsTesting] = useState(false);

    const refreshState = async () => {
        try {
            const snap = await invoke('local_ai_get_state');
            setStateSnapshot(snap);
            return snap;
        } catch (err) {
            toast.error(`读取本地 AI 状态失败：${err}`, { style: toastStyle });
            return null;
        }
    };

    const runProbe = async (ollamaEndpoint) => {
        setProbing(true);
        try {
            const report = await invoke('local_ai_probe_hardware', {
                ollamaEndpoint: ollamaEndpoint || null,
            });
            setHardwareReport(report);
            setServiceConfig((prev) => {
                if (!prev || prev.backend) return prev;
                return {
                    ...prev,
                    backend: report.recommendation.primary_backend,
                };
            });
        } catch (err) {
            toast.error(`硬件检测失败：${err}`, { style: toastStyle });
        } finally {
            setProbing(false);
        }
    };

    useEffect(() => {
        let mounted = true;
        invoke('local_ai_get_catalog')
            .then((cat) => {
                if (mounted) setCatalog(cat);
            })
            .catch(() => {});
        refreshState();
        runProbe(serviceConfig?.ollamaEndpoint);

        const unlistenDownload = listen('local-ai://download-progress', ({ payload }) => {
            if (!mounted || !payload?.model_id) return;
            setDownloads((prev) => ({
                ...prev,
                [payload.model_id]: payload,
            }));
            if (payload.status === 'completed' || payload.status === 'error' || payload.status === 'cancelled') {
                refreshState();
            }
        });

        const unlistenRuntimeProgress = listen('local-ai://runtime-progress', ({ payload }) => {
            if (!mounted) return;
            setRuntimeInstall(payload);
            if (payload?.percent >= 100) {
                refreshState();
            }
        });

        const unlistenRuntimeStatus = listen('local-ai://runtime-status', ({ payload }) => {
            if (!mounted) return;
            setStateSnapshot((prev) => (prev ? { ...prev, runtime_status: payload } : prev));
        });

        return () => {
            mounted = false;
            unlistenDownload.then((fn) => fn());
            unlistenRuntimeProgress.then((fn) => fn());
            unlistenRuntimeStatus.then((fn) => fn());
        };
    }, []);

    const installedMap = useMemo(() => {
        const map = new Map();
        for (const item of stateSnapshot?.installed_models || []) {
            map.set(item.id, item);
        }
        return map;
    }, [stateSnapshot]);

    const partialMap = useMemo(() => {
        const map = new Map();
        for (const item of stateSnapshot?.partial_downloads || []) {
            map.set(item.model_id, item.downloaded_bytes);
        }
        return map;
    }, [stateSnapshot]);

    const runtimeMap = useMemo(() => {
        const map = new Map();
        for (const item of stateSnapshot?.installed_runtimes || []) {
            map.set(item.backend, item);
        }
        return map;
    }, [stateSnapshot]);

    const importedOnlyModels = useMemo(() => {
        const catalogIds = new Set((catalog?.models || []).map((m) => m.id));
        return (stateSnapshot?.installed_models || []).filter((m) => !catalogIds.has(m.id));
    }, [catalog, stateSnapshot]);

    if (!serviceConfig) return null;

    const preferredSource = stateSnapshot?.settings?.preferred_source || 'modelscope';
    const currentBackend =
        serviceConfig.backend || hardwareReport?.recommendation?.primary_backend || 'vulkan';
    const runtimeStatus = stateSnapshot?.runtime_status;
    const isMac = hardwareReport?.profile?.os === 'mac_os';
    const hasCudaGpu = Boolean(
        hardwareReport?.profile?.gpus?.some((g) => g.vendor === 'nvidia' && g.cuda_driver_version)
    );

    const activateInstalledModel = (modelInfo, catalogMeta) => {
        const nextBackend = currentBackend === 'ollama' ? hardwareReport?.recommendation?.primary_backend || 'vulkan' : currentBackend;
        setServiceConfig({
            ...serviceConfig,
            backend: nextBackend,
            modelId: modelInfo.id,
            modelPath: modelInfo.path,
            promptProfile: catalogMeta?.prompt_profile || modelInfo.prompt_profile || 'generic',
            temperature: catalogMeta?.default_temperature ?? 0.2,
            topP: catalogMeta?.default_top_p ?? 0.9,
        });
        toast.success(`已启用模型：${modelInfo.name}`, { style: toastStyle });
    };

    const handleDownloadModel = async (model) => {
        try {
            setDownloads((prev) => ({
                ...prev,
                [model.id]: { model_id: model.id, status: 'downloading', percent: 0 },
            }));
            const installed = await invoke('local_ai_download_model', {
                modelId: model.id,
                source: preferredSource,
            });
            await refreshState();
            activateInstalledModel(installed, model);
        } catch (err) {
            toast.error(String(err), { style: toastStyle });
            await refreshState();
        }
    };

    const handleCancelDownload = async (modelId) => {
        await invoke('local_ai_cancel_download', { modelId });
    };

    const handleDeleteModel = async (modelId) => {
        try {
            await invoke('local_ai_delete_model', { modelId });
            if (serviceConfig.modelId === modelId) {
                setServiceConfig({ ...serviceConfig, modelId: '', modelPath: '' });
            }
            await refreshState();
            toast.success('已清理模型文件', { style: toastStyle });
        } catch (err) {
            toast.error(`删除失败：${err}`, { style: toastStyle });
        }
    };

    const handleChangeModelsDir = async () => {
        const selected = await openDialog({
            directory: true,
            multiple: false,
            title: '选择本地 AI 模型存储目录',
        });
        if (!selected || typeof selected !== 'string') return;
        try {
            await invoke('local_ai_update_settings', { patch: { models_dir: selected } });
            await refreshState();
            toast.success('模型存储目录已更新', { style: toastStyle });
        } catch (err) {
            toast.error(String(err), { style: toastStyle });
        }
    };

    const handleImportGguf = async () => {
        const selected = await openDialog({
            directory: false,
            multiple: false,
            title: '选择本地 GGUF 翻译模型文件',
            filters: [{ name: 'GGUF 模型文件', extensions: ['gguf'] }],
        });
        if (!selected || typeof selected !== 'string') return;
        try {
            const imported = await invoke('local_ai_import_gguf', {
                path: selected,
                copyToDir: false,
            });
            await refreshState();
            activateInstalledModel(imported, null);
        } catch (err) {
            toast.error(`导入失败：${err}`, { style: toastStyle });
        }
    };

    const handleInstallRuntime = async (runtimeId) => {
        try {
            setRuntimeInstall({ runtime_id: runtimeId, percent: 0, detail: '准备下载推理引擎...' });
            await invoke('local_ai_install_runtime', { runtimeId });
            await refreshState();
            toast.success('推理引擎安装完成', { style: toastStyle });
        } catch (err) {
            toast.error(String(err), { style: toastStyle });
        } finally {
            setTimeout(() => setRuntimeInstall(null), 1500);
        }
    };

    const handleUnloadRuntime = async () => {
        const nextStatus = await invoke('local_ai_unload_runtime');
        setStateSnapshot((prev) => (prev ? { ...prev, runtime_status: nextStatus } : prev));
        toast.success('已释放显存与推理进程', { style: toastStyle });
    };

    const handleSaveOnly = () => {
        setServiceConfig(serviceConfig, true);
        updateServiceList(instanceKey);
        onClose();
    };

    const handleSaveAndTest = async () => {
        setIsTesting(true);
        try {
            const output = await translate('Hello, world!', Language.auto, Language.zh_cn, {
                config: serviceConfig,
                detect: 'en',
            });
            toast.success(`测试通过：${output}`, { style: toastStyle });
            setServiceConfig(serviceConfig, true);
            updateServiceList(instanceKey);
            onClose();
        } catch (err) {
            toast.error(`测试失败：${err}`, { style: toastStyle });
        } finally {
            setIsTesting(false);
        }
    };

    const profile = hardwareReport?.profile;
    const recommendation = hardwareReport?.recommendation;
    const recommendedRuntimeId = isMac
        ? 'macos-metal'
        : currentBackend === 'cuda'
        ? 'win-cuda'
        : currentBackend === 'cpu'
        ? 'win-cpu'
        : 'win-vulkan';
    const currentRuntimeEntry = runtimeMap.get(currentBackend === 'ollama' ? 'vulkan' : currentBackend);

    return (
        <div className='space-y-4 pb-2'>
            <Toaster />

            <Input
                label='服务名称'
                labelPlacement='outside-left'
                variant='bordered'
                value={serviceConfig[INSTANCE_NAME_CONFIG_KEY] || ''}
                classNames={{
                    base: 'justify-between',
                    label: 'text-[length:--nextui-font-size-medium]',
                    mainWrapper: 'max-w-[55%]',
                }}
                onValueChange={(val) =>
                    setServiceConfig({ ...serviceConfig, [INSTANCE_NAME_CONFIG_KEY]: val })
                }
            />

            {/* 1. 硬件体检与加速状态卡 */}
            <Card shadow='none' className='bg-content2/70 border border-default-200'>
                <CardBody className='space-y-2.5 text-sm'>
                    <div className='flex items-center justify-between gap-2'>
                        <div className='flex items-center gap-2'>
                            <span className='font-semibold'>硬件体检与部署推荐</span>
                            {recommendation && (
                                <Chip size='sm' color='primary' variant='flat'>
                                    {recommendation.tier_label}
                                </Chip>
                            )}
                        </div>
                        <Button
                            size='sm'
                            variant='flat'
                            isLoading={probing}
                            onPress={() => runProbe(serviceConfig.ollamaEndpoint)}
                        >
                            重新检测
                        </Button>
                    </div>

                    {probing && !hardwareReport ? (
                        <div className='flex items-center gap-2 py-2 text-default-500'>
                            <Spinner size='sm' />
                            <span>正在检测 CPU / GPU / NPU 与本机 Ollama 环境...</span>
                        </div>
                    ) : profile && recommendation ? (
                        <div className='space-y-2 text-xs text-default-600'>
                            <div className='grid grid-cols-1 sm:grid-cols-2 gap-1.5'>
                                <div>
                                    <span className='text-default-400'>处理器：</span>
                                    {profile.cpu_name}（{profile.logical_cores} 线程
                                    {profile.avx2 ? ' · AVX2' : ''}
                                    {profile.neon ? ' · NEON' : ''}）
                                </div>
                                <div>
                                    <span className='text-default-400'>系统内存：</span>
                                    {Math.round(profile.total_ram_mb / 1024)} GB（可用{' '}
                                    {(profile.available_ram_mb / 1024).toFixed(1)} GB）
                                </div>
                            </div>

                            <div>
                                <span className='text-default-400'>图形加速 (GPU)：</span>
                                {profile.gpus.length === 0 ? (
                                    <span>未检测到可用加速 GPU，将使用 CPU 推理</span>
                                ) : (
                                    <span>
                                        {profile.gpus
                                            .map((g) => {
                                                const vram =
                                                    g.dedicated_vram_mb > 0
                                                        ? `${(g.dedicated_vram_mb / 1024).toFixed(1)} GB 显存`
                                                        : `${Math.round(g.shared_vram_mb / 1024)} GB 统一/共享内存`;
                                                const caps = [
                                                    g.cuda_driver_version ? `CUDA ${g.cuda_driver_version}` : null,
                                                    g.supports_vulkan ? 'Vulkan' : null,
                                                    g.supports_metal ? 'Metal' : null,
                                                ]
                                                    .filter(Boolean)
                                                    .join('/');
                                                return `${g.name} (${vram}${caps ? ` · ${caps}` : ''})`;
                                            })
                                            .join('；')}
                                    </span>
                                )}
                            </div>

                            <div>
                                <span className='text-default-400'>神经网络引擎 (NPU)：</span>
                                <span>{recommendation.npu_summary}</span>
                            </div>

                            <div className='rounded-md bg-primary/10 px-2.5 py-1.5 text-primary-700 dark:text-primary-300'>
                                {recommendation.backend_reason}（可用推理预算约{' '}
                                {(recommendation.memory_budget_mb / 1024).toFixed(1)} GB）
                            </div>
                        </div>
                    ) : null}
                </CardBody>
            </Card>

            {/* 本机 Ollama 快捷复用提示 */}
            {recommendation?.ollama_reusable_models?.length > 0 && (
                <Card shadow='none' className='bg-success/10 border border-success/30'>
                    <CardBody className='flex flex-row items-center justify-between gap-2 py-2.5 text-xs'>
                        <div>
                            <p className='font-medium text-success-700 dark:text-success-400'>
                                检测到本机 Ollama 已安装翻译模型：{recommendation.ollama_reusable_models.join('、')}
                            </p>
                            <p className='text-default-500'>可直接复用已有模型，无需重复下载。</p>
                        </div>
                        <Button
                            size='sm'
                            color='success'
                            variant='flat'
                            onPress={() => {
                                setServiceConfig({
                                    ...serviceConfig,
                                    backend: 'ollama',
                                    ollamaModel: recommendation.ollama_reusable_models[0],
                                });
                                toast.success(
                                    `已切换为复用 Ollama：${recommendation.ollama_reusable_models[0]}`,
                                    { style: toastStyle }
                                );
                            }}
                        >
                            直接启用
                        </Button>
                    </CardBody>
                </Card>
            )}

            {/* 2. 翻译特化模型推荐与下载管理 */}
            <div className='space-y-2'>
                <div className='flex flex-wrap items-center justify-between gap-2'>
                    <div>
                        <h4 className='text-sm font-semibold'>翻译特化模型目录（上限 ≤ 7B）</h4>
                        <p className='text-xs text-default-400'>
                            已根据您的设备自动匹配最合适参数规模与量化精度
                        </p>
                    </div>
                    <Select
                        aria-label='下载镜像源'
                        size='sm'
                        className='w-44'
                        selectedKeys={[preferredSource]}
                        onSelectionChange={async (keys) => {
                            const val = Array.from(keys)[0];
                            if (!val) return;
                            await invoke('local_ai_update_settings', {
                                patch: { preferred_source: val },
                            });
                            await refreshState();
                        }}
                    >
                        <SelectItem key='modelscope'>魔搭 ModelScope（优先）</SelectItem>
                        <SelectItem key='hf_mirror'>HF-Mirror 镜像</SelectItem>
                    </Select>
                </div>

                <div className='space-y-2'>
                    {(recommendation?.recommendations || []).map((rec) => {
                        const model = rec.model;
                        const installed = installedMap.get(model.id);
                        const dl = downloads[model.id];
                        const isDownloading = dl?.status === 'downloading' || dl?.status === 'verifying';
                        const partialBytes = partialMap.get(model.id) || 0;
                        const isActive =
                            currentBackend !== 'ollama' && serviceConfig.modelId === model.id;
                        const badge = FIT_BADGE_MAP[rec.fit_level] || FIT_BADGE_MAP.fallback;

                        return (
                            <Card
                                key={model.id}
                                shadow='none'
                                className={`border ${
                                    isActive
                                        ? 'border-primary bg-primary/5'
                                        : 'border-default-200 bg-content1'
                                }`}
                            >
                                <CardBody className='p-3 space-y-2'>
                                    <div className='flex items-start justify-between gap-2'>
                                        <div className='space-y-1'>
                                            <div className='flex flex-wrap items-center gap-1.5'>
                                                <span className='text-sm font-medium'>{model.name}</span>
                                                <Chip size='sm' color={badge.color} variant='flat'>
                                                    {badge.label}
                                                </Chip>
                                                <Chip size='sm' variant='bordered'>
                                                    {model.quant} · {model.languages_count} 语种
                                                </Chip>
                                                {isActive && (
                                                    <Chip size='sm' color='success' variant='solid'>
                                                        当前使用
                                                    </Chip>
                                                )}
                                            </div>
                                            <p className='text-xs text-default-500'>{model.highlights}</p>
                                            <p className='text-[11px] text-default-400'>
                                                磁盘约 {(model.disk_size_mb / 1024).toFixed(1)} GB · 建议预算{' '}
                                                {(model.vram_required_mb / 1024).toFixed(1)} GB
                                            </p>
                                            {model.license_notice && (
                                                <p className='text-[11px] text-warning-600 dark:text-warning-400'>
                                                    {model.license_notice}
                                                </p>
                                            )}
                                        </div>

                                        <div className='flex shrink-0 items-center gap-1.5'>
                                            {installed ? (
                                                <>
                                                    {!isActive && (
                                                        <Button
                                                            size='sm'
                                                            color='primary'
                                                            variant='flat'
                                                            onPress={() =>
                                                                activateInstalledModel(installed, model)
                                                            }
                                                        >
                                                            设为当前
                                                        </Button>
                                                    )}
                                                    <Button
                                                        size='sm'
                                                        color='danger'
                                                        variant='light'
                                                        onPress={() => handleDeleteModel(model.id)}
                                                    >
                                                        删除
                                                    </Button>
                                                </>
                                            ) : isDownloading ? (
                                                <Button
                                                    size='sm'
                                                    color='warning'
                                                    variant='flat'
                                                    onPress={() => handleCancelDownload(model.id)}
                                                >
                                                    暂停
                                                </Button>
                                            ) : (
                                                <Button
                                                    size='sm'
                                                    color={rec.fit_level === 'best' ? 'primary' : 'default'}
                                                    variant={rec.fit_level === 'best' ? 'solid' : 'flat'}
                                                    onPress={() => handleDownloadModel(model)}
                                                >
                                                    {partialBytes > 0 ? '继续下载' : '一键下载'}
                                                </Button>
                                            )}
                                        </div>
                                    </div>

                                    {isDownloading && (
                                        <div className='space-y-1'>
                                            <Progress
                                                size='sm'
                                                value={dl?.percent || 0}
                                                aria-label={`${model.name} 下载进度`}
                                            />
                                            <div className='flex justify-between text-[11px] text-default-400'>
                                                <span>
                                                    {dl?.status === 'verifying'
                                                        ? dl.detail
                                                        : `源：${dl?.source || preferredSource} · ${formatBytes(
                                                              dl?.downloaded_bytes || 0
                                                          )} / ${formatBytes(dl?.total_bytes || 0)}`}
                                                </span>
                                                <span>
                                                    {dl?.speed_bytes_per_sec
                                                        ? `${formatBytes(dl.speed_bytes_per_sec)}/s`
                                                        : ''}
                                                </span>
                                            </div>
                                        </div>
                                    )}
                                    {!isDownloading && partialBytes > 0 && !installed && (
                                        <p className='text-[11px] text-default-400'>
                                            已缓存断点数据：{formatBytes(partialBytes)}，点击「继续下载」可断点续传
                                        </p>
                                    )}
                                </CardBody>
                            </Card>
                        );
                    })}

                    {/* 用户导入的自定义 GGUF 模型 */}
                    {importedOnlyModels.map((imp) => {
                        const isActive =
                            currentBackend !== 'ollama' && serviceConfig.modelId === imp.id;
                        return (
                            <Card
                                key={imp.id}
                                shadow='none'
                                className={`border ${
                                    isActive ? 'border-primary bg-primary/5' : 'border-default-200'
                                }`}
                            >
                                <CardBody className='p-3 flex flex-row items-center justify-between gap-2'>
                                    <div>
                                        <div className='flex items-center gap-1.5'>
                                            <span className='text-sm font-medium'>{imp.name}</span>
                                            <Chip size='sm' variant='flat'>
                                                本地导入
                                            </Chip>
                                            {isActive && (
                                                <Chip size='sm' color='success' variant='solid'>
                                                    当前使用
                                                </Chip>
                                            )}
                                        </div>
                                        <p className='text-[11px] text-default-400 truncate max-w-md'>
                                            {formatBytes(imp.size_bytes)} · {imp.path}
                                        </p>
                                    </div>
                                    <div className='flex gap-1.5'>
                                        {!isActive && (
                                            <Button
                                                size='sm'
                                                color='primary'
                                                variant='flat'
                                                onPress={() => activateInstalledModel(imp, null)}
                                            >
                                                设为当前
                                            </Button>
                                        )}
                                        <Button
                                            size='sm'
                                            color='danger'
                                            variant='light'
                                            onPress={() => handleDeleteModel(imp.id)}
                                        >
                                            移除
                                        </Button>
                                    </div>
                                </CardBody>
                            </Card>
                        );
                    })}
                </div>

                {/* 存储目录与本地导入 */}
                <div className='flex flex-wrap items-center justify-between gap-2 pt-1 text-xs'>
                    <div className='text-default-500 truncate max-w-[60%]'>
                        模型目录：{stateSnapshot?.settings?.models_dir || '加载中...'}
                    </div>
                    <div className='flex gap-2'>
                        <Button size='sm' variant='flat' onPress={handleChangeModelsDir}>
                            更改目录
                        </Button>
                        <Button size='sm' variant='flat' onPress={handleImportGguf}>
                            导入本地 GGUF
                        </Button>
                    </div>
                </div>
            </div>

            <Divider />

            {/* 3. 推理引擎与显存生命周期控制 */}
            <div className='space-y-3'>
                <h4 className='text-sm font-semibold'>推理加速引擎与显存控制</h4>

                <div className='grid grid-cols-1 sm:grid-cols-2 gap-3'>
                    <Select
                        label='推理后端'
                        size='sm'
                        selectedKeys={[currentBackend]}
                        onSelectionChange={(keys) => {
                            const val = Array.from(keys)[0];
                            if (val) setServiceConfig({ ...serviceConfig, backend: val });
                        }}
                    >
                        {!isMac && hasCudaGpu && (
                            <SelectItem key='cuda'>NVIDIA CUDA GPU（按需下载）</SelectItem>
                        )}
                        {!isMac && <SelectItem key='vulkan'>内置 Vulkan 通用 GPU</SelectItem>}
                        {isMac && <SelectItem key='metal'>内置 Apple Metal GPU</SelectItem>}
                        <SelectItem key='cpu'>CPU 通用模式（回退）</SelectItem>
                        <SelectItem key='ollama'>复用本机 Ollama 服务</SelectItem>
                    </Select>

                    <Select
                        label='显存自动卸载策略'
                        size='sm'
                        selectedKeys={[String(serviceConfig.idleTimeoutSecs ?? 300)]}
                        onSelectionChange={async (keys) => {
                            const val = Number(Array.from(keys)[0] ?? 300);
                            setServiceConfig({ ...serviceConfig, idleTimeoutSecs: val });
                            await invoke('local_ai_update_settings', {
                                patch: { idle_timeout_secs: val },
                            });
                        }}
                    >
                        {IDLE_TIMEOUT_OPTIONS.map((opt) => (
                            <SelectItem key={opt.key}>{opt.label}</SelectItem>
                        ))}
                    </Select>
                </div>

                {currentBackend === 'ollama' ? (
                    <div className='grid grid-cols-1 sm:grid-cols-2 gap-2'>
                        <Input
                            size='sm'
                            label='Ollama 地址'
                            value={serviceConfig.ollamaEndpoint || ''}
                            onValueChange={(val) =>
                                setServiceConfig({ ...serviceConfig, ollamaEndpoint: val })
                            }
                        />
                        <Input
                            size='sm'
                            label='Ollama 模型名'
                            placeholder='例如 hy-mt3:7b 或 translategemma:4b'
                            value={serviceConfig.ollamaModel || ''}
                            onValueChange={(val) =>
                                setServiceConfig({ ...serviceConfig, ollamaModel: val })
                            }
                        />
                    </div>
                ) : (
                    <div className='rounded-lg border border-default-200 p-2.5 space-y-2 text-xs'>
                        <div className='flex flex-wrap items-center justify-between gap-2'>
                            <div className='flex items-center gap-2'>
                                <span
                                    className={`inline-block h-2 w-2 rounded-full ${
                                        runtimeStatus?.running ? 'bg-success' : 'bg-default-400'
                                    }`}
                                />
                                <span>
                                    引擎状态：
                                    {runtimeStatus?.running
                                        ? `运行中（${runtimeStatus.backend.toUpperCase()} · 已加载 ${runtimeStatus.model_id}）`
                                        : '未加载（将在首次翻译时按需冷启动）'}
                                </span>
                            </div>
                            <div className='flex gap-1.5'>
                                {runtimeStatus?.running && (
                                    <Button
                                        size='sm'
                                        color='warning'
                                        variant='flat'
                                        onPress={handleUnloadRuntime}
                                    >
                                        立即释放显存
                                    </Button>
                                )}
                                <Button
                                    size='sm'
                                    variant='flat'
                                    isLoading={Boolean(runtimeInstall)}
                                    onPress={() => handleInstallRuntime(recommendedRuntimeId)}
                                >
                                    {currentRuntimeEntry?.installed
                                        ? currentRuntimeEntry.bundled
                                            ? '内置引擎已就绪'
                                            : '更新/修复引擎'
                                        : '下载安装推理引擎'}
                                </Button>
                            </div>
                        </div>
                        {runtimeInstall && (
                            <Progress
                                size='sm'
                                label={runtimeInstall.detail}
                                value={runtimeInstall.percent || 0}
                            />
                        )}
                    </div>
                )}

                {/* 高级设置折叠 */}
                <div>
                    <Button
                        size='sm'
                        variant='light'
                        onPress={() => setShowAdvanced((v) => !v)}
                    >
                        {showAdvanced ? '收起高级提示词设置' : '展开高级提示词与流式设置'}
                    </Button>
                    {showAdvanced && (
                        <div className='mt-2 space-y-2 rounded-lg border border-default-200 p-3'>
                            <div className='flex items-center justify-between'>
                                <span className='text-xs'>流式输出（实时逐字显示译文）</span>
                                <Switch
                                    size='sm'
                                    isSelected={serviceConfig.stream !== false}
                                    onValueChange={(v) =>
                                        setServiceConfig({ ...serviceConfig, stream: v })
                                    }
                                />
                            </div>
                            <div className='flex items-center justify-between'>
                                <span className='text-xs'>使用自定义 Prompt 覆盖特化模型内置模板</span>
                                <Switch
                                    size='sm'
                                    isSelected={Boolean(serviceConfig.useCustomPrompt)}
                                    onValueChange={(v) =>
                                        setServiceConfig({ ...serviceConfig, useCustomPrompt: v })
                                    }
                                />
                            </div>
                            {serviceConfig.useCustomPrompt && (
                                <Textarea
                                    size='sm'
                                    label='User Prompt（支持 $text / $from / $to / $detect）'
                                    value={serviceConfig.promptList?.[1]?.content || ''}
                                    onValueChange={(val) => {
                                        const next = [...(serviceConfig.promptList || DEFAULT_PROMPT_LIST)];
                                        next[1] = { role: 'user', content: val };
                                        setServiceConfig({ ...serviceConfig, promptList: next });
                                    }}
                                />
                            )}
                        </div>
                    )}
                </div>
            </div>

            <div className='flex gap-2 pt-2'>
                <Button
                    fullWidth
                    variant='flat'
                    onPress={handleSaveOnly}
                >
                    保存配置
                </Button>
                <Button
                    fullWidth
                    color='primary'
                    isLoading={isTesting}
                    onPress={handleSaveAndTest}
                >
                    保存并测试翻译
                </Button>
            </div>
        </div>
    );
}
