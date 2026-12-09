# 8.1.4.4 输出布局

`8.1.4.4` 包含 8 个水平声道、1 个 LFE、4 个上方声道和 4 个下方声道，对应 [Microsoft Spatial Sound 的 17 路静态床](https://learn.microsoft.com/en-us/windows/win32/coreaudio/spatial-sound)。CLI、C ABI 和桌面批渲染使用同一个布局 ID。可以保留标准几何、导入实测坐标，或直接选用[四套 Windows 几何预设](WINDOWS_SPEAKER_GEOMETRY.md)。这些选项均不会改变系统的活动空间格式。

```sh
mradm render -i input.wav -o bed.wav --renderer saf --output-layout 8.1.4.4 --speaker-geometry windows-sonic
mradm speaker-geometry-template 8.1.4.4 --speaker-geometry dolby-atmos-headphones
```

## 声道与顺序

文件和流的顺序与 Windows `AudioObjectType` 的第 1 到 17 位一致。表中方位角左正右负。标准值沿用项目的 7.1.4 几何，底层与顶层上下对称。Windows 预设使用同一角色的测量值，覆盖所有 16 个有方向的声道。

| 声道（从 1 开始） | 角色 | ADM 标签 | 标准方位 / 仰角 |
|---|---|---|---|
| 1–2 | 前左、前右 | M+030、M-030 | ±30° / 0° |
| 3 | 中置 | M+000 | 0° / 0° |
| 4 | LFE | LFE1 | 不参与对象定位 |
| 5–6 | 侧左、侧右 | M+090、M-090 | ±90° / 0° |
| 7–8 | 后左、后右 | M+135、M-135 | ±135° / 0° |
| 9–10 | 顶前左、顶前右 | U+045、U-045 | ±45° / +30° |
| 11–12 | 顶后左、顶后右 | U+135、U-135 | ±135° / +30° |
| 13–14 | 底前左、底前右 | B+045、B-045 | ±45° / −30° |
| 15–16 | 底后左、底后右 | B+135、B-135 | ±135° / −30° |
| 17 | 后中 | M+180 | 180° / 0° |

Windows 系统空间音频监听检查端点的原生静态掩码，然后请求 `0x3FFFE`，每路绑定一个静态对象，不申请动态对象或额外的 StereoLeft / StereoRight。端点缺少所需静态类型时报告不支持。macOS 可渲染相同的扬声器文件，Apple SpatialMixer 和 Apple 固定几何没有该布局的映射。

## 渲染与交付

- EAR 和 SAF VBAP 支持离线渲染与文件流式渲染。SAF VBAP 也支持 Scene 流式渲染。
- Triple Balance Standard 使用上、中、下三层等功率分配，支持上述三种流程。上下层各有前后两对扬声器，中层包含后中。D 模式支持 48 kHz 离线渲染。对象尺寸、标准 7.1.2 bed 和控制时钟沿用相应模式的规则。床的顶中输入等功率送往同侧顶前与顶后，四个下方声道可由对象驱动。布局只有一个 LFE。
- PCM WAV 写 BW64，浮点 WAV 写 RF64。两者均用 ADM DirectSpeakers AXML 和 CHNA 描述顺序。普通 17 声道 WAVE 缺少 ADM 和可用掩码时，可用 `--input-layout 8.1.4.4` 按上表解释。
- 浮点 PCM CAF 使用 `UseChannelDescriptions` 写出 17 个声道描述。两个底后声道使用球坐标。有些工具只显示通道数，CoreAudio 的 `kAudioFilePropertyChannelLayout` 可读取完整描述。
- 48 kHz Opus/MKA 使用离散声道映射与 `OUTPUT_LAYOUT=8.1.4.4` 标签，播放端需要理解该顺序。FLAC、APAC 和 IAMF 未提供此布局的交付映射。

## 验证

`mradm-engine` 的 `static_bed` 测试覆盖 17 个声道槽位、底后对象、文件流式渲染和三层尺寸增益。CLI 的 `static_bed_8144_writes_seventeen_identifiable_wave_and_caf_channels` 用不同的声道信号验证 WAV／CAF，并重新导入生成的 ADM WAV 核对绑定。Windows 的 `public_layouts_match_the_object_routing_plans` 检查掩码以及每个槽位的对象位。需要检查实际端点时，`default_endpoint_submits_all_layouts_without_rust_allocations` 使用静音数据运行，默认不加入自动测试。
