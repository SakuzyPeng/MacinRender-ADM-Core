# ROOM 平衡参考监听室 v1 试听候选（30 ms / −9 dB）

按输入采样率选择 `48000/room.json` 或 `96000/room.json` 并指定同采样率个人 SOFA 或多距离 HRIR 目录。此候选包面向离线试听，同时支持 ADM 直出渲染以及 7.1.4、9.1.6、22.2 虚拟音箱输入，内置 7.1.4、9.1.6、22.2 的音箱校准和独立的 22.2 左右低音箱（`spatial_lfe`）。

## 设计要点

本候选包直接派生自正式预设 [`reference-7x6x3.2-corrected-v1`](../../reference-7x6x3.2-corrected-v1/room.json)（48 kHz）与 [`reference-7x6x3.2-fullband-96k-v1`](../../reference-7x6x3.2-fullband-96k-v1/room.json)（96 kHz），保持同样的 7 × 6 × 3.2 m 房间几何、监听点 `(3.4, 3.0, 1.2) m` 与 0.94 吸声边界（28 个参考位置早期反射峰均 ≤ −19.45 dB），并针对试听反馈作出四项调整：

- **30 ms 物理晚场预延迟**：48 kHz 设为 `late_predelay_seconds = 0.03`；96 kHz 扣除原生 96 kHz 晚场滤波引入的 `common_guard_samples = 532` 帧延时（`5.541667 ms`），设为 `late_predelay_seconds = 0.024458333333333332`，保持两个采样率的物理晚场起始均为 `30.000 ms`。
- **−9 dB 晚场电平**：相对官方 v1 晚场能量衰减 `9.0 dB`（`late_energy = 0.027061886`），在保留自然空间包络的同时消除过强早期／晚期反射引起的窄带染色与盒子感。
- **平直单位 EQ**：将原 v1 用于补偿高晚场的低频补偿滤波替换为单位响应 `eq.f64 = [1.0]`，使 48 kHz 与 96 kHz 在 28 个参考位置上的运营频响偏差均位于 `[−1.05, +0.98] dB`（28/28 通过，最大通道离散 `1.78 dB`，1/12 倍频程峰谷 `1.14–2.62 dB`）。
- **跨采样率正交方向均衡**：通过 [`scripts/room/direction_mix.py`](../../../../scripts/room/direction_mix.py) 对 32 个世界方向施加同一组频率无关实正交矩阵（满足 `Q^T Q = I` 且 `1^T Q = 1^T`），逐采样保留全向合成声压与方向能量和，消除原 v1 晚场的左右耳偏置（对称接收器 500–2000 Hz 偏置 `< 0.001 dB`，镜像耳差 `< 0.0012 dB`，48 kHz 与 96 kHz 双耳频带差异 `< 0.006 dB`）。个人 HRIR 仍完整保留自身方向与耳间特性。

关于声学报告适用范围：本包逐采样保留官方 v1 的全向晚场脉冲响应形状（反射场平均 `T20 = 0.287 s`、`T30 = 0.285 s`），但由于 −9 dB 晚场电平与 30 ms 物理预延迟，`scripts/room/check-acoustics.py` 的传统总 RIR 及反射场逐频带 RT60 掩膜不作为本试听候选的通过门槛。

## 使用示例

```sh
# 单文件个人 SOFA（48 kHz）
mradm room-check resources/rooms/candidates/reference-v1-audition/48000/room.json --sofa /path/to/personal.sofa
mradm render -i /path/input.wav -o /path/output.wav --renderer room-binaural \
  --room resources/rooms/candidates/reference-v1-audition/48000/room.json \
  --sofa /path/to/personal.sofa --room-quality exact

# 多距离 HRIR 目录（48 kHz 或 96 kHz）
mradm room-check resources/rooms/candidates/reference-v1-audition/96000/room.json --sofa /path/to/hrir-96k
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
