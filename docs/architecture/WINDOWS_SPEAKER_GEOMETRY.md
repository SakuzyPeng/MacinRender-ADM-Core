# Windows 扬声器几何预设

EAR、SAF VBAP 和 Triple Balance 在 macOS 和 Windows 上都可以使用这些内置坐标。四套预设只描述扬声器相对听者的方向。选择预设不会开启系统空间音效、加载厂商 HRTF、编码 Atmos/DTS，或将输出布局改为双耳。Apple 渲染器继续使用 CoreAudio 的固定几何。

## 坐标来源

2026-12-09 在 Windows 11 x64 build 26200 的同一播放端点逐项切换格式，确认 [ActiveSpatialAudioFormat](https://learn.microsoft.com/en-us/uwp/api/windows.media.audio.spatialaudiodeviceconfiguration.activespatialaudioformat) 后重新激活 ISpatialAudioClient，使用 [GetStaticObjectPosition](https://learn.microsoft.com/en-us/windows/win32/api/spatialaudioclient/nf-spatialaudioclient-ispatialaudioclient-getstaticobjectposition) 读取静态对象 XYZ。Windows 的 X 向右、Y 向上、Z 向后。ADM 方位角取 `atan2(-x,-z)`，仰角取 `atan2(y,hypot(x,z))`，转为度后保留三位小数。没有采用端点报告的距离。坐标是该次活动格式的快照，不保证其他驱动或未来系统版本会返回相同结果。

| CLI 预设 | 前方位 | 侧方位 | 后方位 | 顶前方位 / 仰角 | 顶后方位 / 仰角 |
|---|---:|---:|---:|---:|---:|
| `windows-spatial-off` | ±30° | ±100° | ±150° | ±30° / 60° | ±150° / 60° |
| `windows-sonic` | ±30° | ±90° | ±135° | ±55.86° / 45° | ±124.14° / 45° |
| `dolby-atmos-headphones` | ±26° | ±90° | ±142.5° | ±45° / 45° | ±135° / 45° |
| `dts-headphone-x` | ±30° | ±90° | ±135° | ±45° / 45° | ±135° / 45° |

水平层仰角为 0°。正方位在左，负方位在右。前中和后中方位为 0° 和 180°。底前、底后对与同侧顶前、顶后对的方位相同、仰角相反。LFE 仍走原有路由。未确认活动的 DTS:X Ultra、Dolby Atmos for Speakers 及家庭影院格式没有内置预设。

## 输出布局映射

按每个布局的声道角色匹配静态对象，文件仍按原布局的标签、声道数和顺序输出。下表列出未测得方向而保留标准坐标的声道。文件渲染准备日志也会列出这些标签。

| 输出布局 | 映射与保留项 |
|---|---|
| 5.1、5.1.2、5.1.4 | 全部非 LFE 角色均有对应方向。唯一环绕对按项目的 WAVE 声道掩码使用 BackLeft/BackRight。5.1.2 的 U±030 对应顶前，5.1.4 的 U±110 对应顶后。 |
| 7.1、7.1.4、[8.1.4.4](WINDOWS_STATIC_BED.md) | 全部非 LFE 角色均有对应方向，侧环绕与后环绕分别匹配。 |
| 9.1.4 | 前宽 M±070 保留标准坐标。 |
| 9.1.6 | 前宽 M±070、顶中对 U±110 保留标准坐标。 |
| 22.2 | M±060、U+000、T+000、U±090、U+180、B+000 保留标准坐标。后中及底前左右使用已测方向。 |

这项功能不改变各后端的布局和采样率限制。Triple Balance D 模式仍仅支持 48 kHz 的 9.1.6、8.1.4.4 和实验性 22.2 离线渲染。使用系统空间音频输出设备时，静态声道的位置由当前活动引擎决定，内置几何不能切换该引擎。

## 使用与复核

```sh
mradm render -i input.wav -o output.wav --renderer saf --output-layout 7.1.4 --speaker-geometry windows-sonic
mradm speaker-geometry-template 9.1.6 --speaker-geometry dolby-atmos-headphones > speakers.json
```

模板列出最终使用的全部非 LFE 坐标。修改后可以用 `--speaker-geometry-file speakers.json` 导入。桌面批渲染的“扬声器几何”下拉框使用同一套预设，保留原有自定义文件入口。C ABI v1.56 在 `adm_speaker_geometry_t` 末尾追加了四个值。7.1.4 的[独立回归数据](../../rust/crates/mradm-engine/tests/speaker-geometry-v1)保留该次测量的方向，用于验证导出精度和渲染 PCM。
