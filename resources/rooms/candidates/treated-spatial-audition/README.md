# ROOM 双耳平衡试听版

按输入采样率选择 `48000/room.json` 或 `96000/room.json` 并指定同采样率 HRIR。此包适用于离线试听，含 7.1.4、9.1.6、22.2 的虚拟音箱输入校准和独立的 22.2 左右低音箱。

晚场在制作时使用同一矩阵重新分配 32 个世界方向的压力响应。各方向逐采样的合成声压和平方和均保留。直达、早期散射、预延时及原有逐箱补偿沿用上一版。双耳验收分别测量正前方中置、同相前置和独立镜像音箱。个人 HRIR 保留自己的方向和耳间特性。

```sh
mradm room-check 48000/room.json --hrir /path/to/hrir
mradm render -i /path/input.wav -o /path/output.wav --renderer room-binaural --room 48000/room.json --room-hrir /path/to/hrir --room-quality exact
```

## 从仓库重建晚场

在仓库根目录取得 Git LFS 房间资产后，选择对应采样率的正式模板。制作脚本从包内的 `definition.json` 重建六位置射线场，按同一房间几何和 `controls-final.json` 中的 `neutral_reference` 参数生成 28 个参考位置共用的中性晚场，再施加各位置的校准和方向矩阵。复现这套系数使用了 NumPy 2.3.2、SciPy 1.18.1 和 CPU PyTorch 2.9.1。[获取房间资产](../../README.md#获取和使用)

```sh
candidate=resources/rooms/candidates/treated-spatial-audition
python3 -B "$candidate/rebuild_voiced.py" --jobs 4 \
  --template-package resources/rooms/reference-7x6x3.2-corrected-v1/room.json --output late-48000.f32
python3 -B "$candidate/rebuild_voiced.py" --jobs 4 \
  --template-package resources/rooms/reference-7x6x3.2-fullband-96k-v1/room.json --output late-96000.f32
```

中间包暂存在输出文件所在目录，程序退出时自动清理。重建脚本为六位置射线场显式选择 `--spatial-field-version 1`，对应此试听包发布时的分箱定标和尾窗处理。模板入口会核对中性 FIR 的 SHA-256、射线计算得到的中性电平、成品 FIR 的 SHA-256 和清单中的 `late_energy`。

已有同采样率的空间射线包与校准后的中性包时，可用 `--ray-room /path/ray/room.json --neutral-room /path/neutral/room.json` 提供这两份输入。两种入口都根据中性 FIR 的 SHA-256 核对系数，并使用 `neutral_reference.late_energy` 中对应采样率的电平。

复核方向混合时，在任一重建命令中加入 `--before-direction-mix`，并将输出文件名设为 `unbalanced-late.f32`，即可导出矩阵使用的 FIR。96 kHz 的输入清单记录了这个文件、方向基和制作来源。[96 kHz 方向混合输入清单](96000/direction-mix-input.json)
