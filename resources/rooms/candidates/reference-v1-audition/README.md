# ROOM 平衡参考监听室 v1 试听候选（30 ms / −9 dB）

按输入素材的采样率选择 `48000/room.json` 或 `96000/room.json`。加载器可将支持的个人 SOFA 文件和多距离 SOFA 集合重采样到房间采样率。使用预处理的 `hrir.json` 时，其 `sample_rate` 须与房间一致。

此候选包面向离线试听，支持 ADM 直出渲染以及 7.1.4、9.1.6、22.2 虚拟音箱输入，内置这三种布局的音箱校准和独立的 22.2 左右低音箱（`spatial_lfe`）。

## 设计要点

两档均沿用正式 v1 预设的 7 × 6 × 3.2 m 房间、监听点 `(3.4, 3.0, 1.2) m` 和 0.94 边界吸声系数。28 个参考位置的早期反射峰均 ≤ −19.45 dB。[48 kHz 模板](../../reference-7x6x3.2-corrected-v1/room.json) · [96 kHz 模板](../../reference-7x6x3.2-fullband-96k-v1/room.json)

- **标称晚场预延迟为 30 ms。** 相对于直达声，48 kHz 的晚场发送延迟为 1440 帧。96 kHz 的发送延迟为 2348 帧（`late_predelay_seconds = 0.024458333333333332`），加上晚场 FIR 的 532 帧群延迟，合计 2880 帧。该 FIR 的前振铃在 30 ms 之前已有响应。
- **晚场发送电平降低 9 dB。** 为减轻试听中反馈的窄带染色和盒子感，两档均将 `late_energy` 设为正式 v1 的 `10^(-9/10)` 倍，取值约为 `0.027061886`。
- **低频补偿改为单位 EQ。** 两档均使用 `eq.f64 = [1.0]`。理想全向接收器在 28 个参考位置测得的 50 Hz–16 kHz 三分之一倍频程运营频响偏差约为 −1.05 至 +0.98 dB，各档均有 28/28 个位置通过，最大通道离散为 1.78 dB。取 220–1600 Hz 内的中心频率计算十二分之一倍频程，各位置的峰谷差为 1.14–2.62 dB。
- **两档共用一个方向均衡矩阵。** 频率无关的实正交矩阵 `Q` 满足 `Q^T Q = I` 和 `1^T Q = 1^T`。在 EQ 和发送增益之前，它逐采样保持 `late.f32` 的 32 个世界方向声压之和及声压平方和。渲染时，单位 EQ 替换了正式 v1 的低频补偿，因此全向晚场的低频波形也会改变。[方向混合脚本](../../../../scripts/room/direction_mix.py)

双耳平衡使用对称接收器、22.2 虚拟音箱输入和 0°、±30° 头部朝向测量中置、同相前置和镜像音箱。完整双耳脉冲响应包含直达声、早期反射和晚场，其 500–2000 Hz 最大偏置 < 0.001 dB，最大镜像耳差 < 0.0012 dB。在 20–120 Hz、500–2000 Hz 和 20 Hz–20 kHz 三个测量频段内，同一耳的跨采样率电平差均 < 0.006 dB。[双耳测量脚本](../../../../scripts/room/check-binaural-balance.py)

头部朝前时，用中置的完整脉冲响应减去相同设置下 `late_energy = 0` 的响应，所得晚场在 500–2000 Hz 的左右耳差约为 0.0174 dB。使用个人 HRIR 时，双耳响应会反映该接收器的方向与耳间特性。

在 28 个参考位置，反射场（早期反射与晚场之和）的平均 T20 约为 0.288 s，T30 约为 0.285 s。总脉冲响应和反射场的逐频带 RT60 掩膜在此试听候选中仅作观测指标。[声学测量脚本](../../../../scripts/room/check-acoustics.py)

## 使用示例

```sh
# 48 kHz 输入素材，单个个人 SOFA 文件
mradm room-check resources/rooms/candidates/reference-v1-audition/48000/room.json --sofa /path/to/personal.sofa
mradm render -i /path/input.wav -o /path/output.wav --renderer room-binaural \
  --room resources/rooms/candidates/reference-v1-audition/48000/room.json \
  --sofa /path/to/personal.sofa --room-quality exact

# 96 kHz 输入素材，多距离 SOFA 集合目录
mradm room-check resources/rooms/candidates/reference-v1-audition/96000/room.json --hrir /path/to/hrir-96k
mradm render -i /path/input-96k.wav -o /path/output-96k.wav --renderer room-binaural \
  --room resources/rooms/candidates/reference-v1-audition/96000/room.json \
  --room-hrir /path/to/hrir-96k --room-quality exact
```

## 从仓库重建晚场

在仓库根目录拉取 Git LFS 房间资产后，可直接由官方 v1 模板与本目录的 `controls.json` 确定性逐字节重建 48 kHz 与 96 kHz 的 `late.f32`（仅需 NumPy）：[获取房间资产](../../README.md#获取和使用)

```sh
candidate=resources/rooms/candidates/reference-v1-audition
python3 -B "$candidate/rebuild_late.py" \
  --template-package resources/rooms/reference-7x6x3.2-corrected-v1/room.json \
  --output late-48000.f32
python3 -B "$candidate/rebuild_late.py" \
  --template-package resources/rooms/reference-7x6x3.2-fullband-96k-v1/room.json \
  --output late-96000.f32
```

脚本会核对模板清单 SHA-256、输入晚场与方向基 SHA-256、成品 `late.f32` SHA-256 以及清单中的 `late_energy`。
