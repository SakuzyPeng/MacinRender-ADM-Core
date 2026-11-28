# ROOM 双耳平衡试听版

按输入采样率选择 `48000/room.json` 或 `96000/room.json` 并指定同采样率 HRIR。此包适用于离线试听，含 7.1.4、9.1.6、22.2 的虚拟音箱输入校准和独立的 22.2 左右低音箱。

晚场在制作时使用同一矩阵重新分配 32 个世界方向的压力响应。各方向逐采样的合成声压和平方和均保留。直达、早期散射、预延时及原有逐箱补偿沿用上一版。双耳验收分别测量正前方中置、同相前置和独立镜像音箱。个人 HRIR 保留自己的方向和耳间特性。

```sh
mradm room-check 48000/room.json --hrir /path/to/hrir
mradm render -i /path/input.wav -o /path/output.wav --renderer room-binaural --room 48000/room.json --room-hrir /path/to/hrir --room-quality exact
```

`rebuild_voiced.py` 从同采样率的六位置射线物理包与中性参考包重建 FIR，使用 NumPy、CPU PyTorch、`direction_mix.py` 和 `controls-final.json`。运行 `python rebuild_voiced.py --ray-room /path/ray/room.json --neutral-room /path/neutral/room.json --settings controls-final.json --output /path/late.f32`，所得 SHA-256 可与采样率目录中的 SHA256SUMS 核对。
