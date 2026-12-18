# 房间包工具

现成预设通过仓库的 [Git LFS 房间资源目录](../../resources/rooms/README.md) 分发，
可直接配合个人 SOFA 使用；获取和加载无需运行制作脚本。

房间运行时不需要 Python。个人 SOFA 由原生代码自动准备；房间预设制作脚本使用 NumPy、SciPy，冻结参考包转换另外
需要 h5py、pyroomacoustics 及已有的连续 HRIR 代码。生成环境版本写入清单，跨平台验证
必须分发同一份资源字节，而不是在各平台分别随机生成资源。

- `pack-reference.py` 将已有冻结组件转为 `room.json` / `hrir.json`；不生成全方向 BRIR 库。
- `generate-room.py` 用 `room-template.json` 生成同类新房间。模板包提供频带 FIR、传播核、
  EQ 和世界方向；定义文件提供几何、早反射吸收和八频带晚场 RT60 / 能量。新晚场采用
  固定种子的有限噪声衰减 FIR，不含运行时反馈，不继承冻结房间的声学通过结论。
  `late.generator` 为 `ray-energy-v1` 时，晚场改由 `ray_energy.py` 用房间几何和单独的晚场材料
  （`late.materials` 的六面八带吸收与散射）做随机射线追踪后合成，形状与方向基不变；字段、
  算法与验收见[方案](../../docs/architecture/ROOM_RAY_ENERGY_LATE_FIELD.md)。射线追踪耗时为分钟级，
  `--jobs N` 用多个进程追踪，输出与 N 无关；包内另写不进入房间身份的 `generation-report.json`。
  各方向在同一时间窗内共享频带能量。若整个尾段的有效命中数不足，且余量超过该频带总能量的
  百万分之一，生成器会报告余量和有效命中数，可增加 `late.rays` 或加宽 `late.histogram_seconds`。
  自测为 `tests/unit/room_ray_energy_test.py`（ctest `mr_adm_room_ray_energy_tests`）。
- [分区参考听音室](../../docs/architecture/ROOM_TREATED_REFERENCE.md)使用版本 2 制作定义。早反射和射线晚场共用墙面多边形、材料与安装方向，48/96 kHz 各从本采样率模板生成。
- 空间房间默认使用 `--spatial-field-version 2`，按连续到达区间校准频带能量，晚场末尾保留 5 ms 淡出。版本 1 用于复现已发布的双耳平衡试听包。`check-acoustics.py` 在每个实测位置输出插值权重、原生与制作 FIR 的八频带衰减和能量差。
- `mradm room-check room.json --hrir /path/to/hrir.json` 检查版本、形状、有限值、哈希、滤波支持
  并准备 FFT，输出资源身份、尾长和缓冲延迟。缺省 `--hrir` 读取包内默认绑定。
- `validate-reference.py` 调用 **Release** `room_impulse`，在验证端显式恢复参考测量的距离
  校准，检查 22.2 的 22 个全频参考位和 6 个补点；临时响应用完即删。
- `compare-replays.py` 比较 Release `room_replay` 的准备系数、HRIR / 分支、PCM 及帧数。
  当前主机输入为 `macos-arm64=.../manifest.json windows-x64=.../manifest.json`，历史 Linux 记录保留。
  使用 `--output report.json` 保存报告。`--allow-partial` 可记录已完成的平台，但报告不会把缺少平台当作通过。
- `compare-realtime.py REFERENCE/manifest.json CANDIDATE/manifest.json --output report.json`
  对同机新旧 realtime 计算完整 HRIR／分支／PCM（含尾声）的舍入误差；认证载荷 SHA-256，
  拒绝帧数、延迟、尾长或输入配置变化、非有限数和静音泄漏。门槛为相对 L2 `2e-5`、
  最大误差／参考峰值 `2e-4`，不允许对齐搜索、增益拟合或裁剪；不能用于放宽 exact。
- `benchmark-prepare.py --library RELEASE_CAPI --room ROOM --hrir COLLECTION --output report.json`
  通过公开 C ABI 分别测无活动句柄的冷准备与保留活动句柄的缓存命中。保留 OS 文件缓存，
  每轮销毁所有句柄；命中仍读取并认证全部层。该计时不代替运行时验收。

新增预设示例：

```sh
python3 scripts/room/generate-room.py \
  --template-package /path/to/reference/room.json \
  --definition /path/to/my-room-definition.json --output /path/to/new-room
build/release/mradm room-check /path/to/new-room/room.json --hrir /path/to/reference/hrir.json
build/release/mradm render -i input.wav -o output.wav --renderer room-binaural \
  --room /path/to/new-room/room.json --room-hrir /path/to/reference/hrir.json --room-metres-per-unit 1.5
```

默认不复制个人 HRIR；播放时独立选择，切换时固定当前个人 HRIR。需要独立分发的包时才
加 `--include-hrir`。所有输出目录必须不存在，生成器不会覆盖另一房间。
v1 动态切换保留相同的晚场世界方向基与算法保护延迟；生成器从模板继承这些组件。
不兼容的包可创建独立会话，不能在现有会话内交叉淡化。

## 直接使用个人 SOFA

`room-binaural` 会在创建会话时原生读取 SOFA、按房间处理采样率准备 48/96 kHz FIR、处理 `Data.Delay` 并构建
插值网格。用户不需要运行 Python，也不需要生成 `hrir.json`。准备过程在播放前执行，
活动数据完全保存在内存中；同一 SOFA 的活动会话共享准备数据，结束后可回收，不建立磁盘缓存。

```sh
build/release/mradm room-check /path/room.json --sofa /path/personal.sofa
build/release/mradm render -i programme.wav -o binaural.wav --renderer room-binaural \
  --room /path/room.json --sofa /path/personal.sofa
```

离线渲染、文件流式渲染和 Scene 流式渲染都支持该入口。C API 沿用
`adm_render_options_set_sofa_path` 或 Scene 配置中的 `rendering.sofa_path`；既有公开结构和
函数签名不变。房间专用原生导入在 `MR_ADM_ENABLE_SOFA=OFF` 的构建也可用，该选项继续控制
其它双耳后端的可选 SOFA 支持。`--room-hrir`／`adm_room_config_t.hrir_manifest` 也接受 SOFA，
并继续兼容原有 HRIR JSON 包。SOFA 单独指定时优先于房间默认绑定；如果同时显式指定 HRIR 包
和 SOFA，两者仍须匹配来源哈希。换房保留当前 HRIR，换个人 SOFA 须创建新会话。

原生入口支持双耳、固定监听点、完整方向覆盖的 SimpleFreeFieldHRIR／GeneralFIR。
一个 SOFA 可以保存单个半径或多个距离层。
保留幅度和完整响应，支持不同采样率及以样本或秒声明的 `Data.Delay`；保护延迟单独报告。
不完整几何、无法识别的左右耳、异常数据或不支持的 HDF5 编码会报错，不静默回退到默认 HRIR。

### 原生 96 kHz

96 kHz 素材选择 `reference-7x6x3.2-fullband-96k-v1`；房间包与素材采样率须一致。
`--room-hrir` / `room-check --hrir` 也可直接传集合目录，读取其 `distance_index.json`。
SkinRLC 的 `mradm.sofa-bank` v1 原始索引直接受支持，默认参考层为 1.5 m；96 kHz 下不经过
48 kHz 中间处理。既有 48 kHz 兼容索引继续可用。公共接口、时序与验证见
[原生 96 kHz 房间](../../docs/architecture/ROOM_NATIVE_96K.md)。

```sh
python3 scripts/room/generate-96k.py \
  --template-package resources/rooms/reference-7x6x3.2-corrected-v1/room.json \
  --output /path/to/new-fullband-96k-room
```

生成目录必须不存在；完整 FIR、生成参数和高频合成依据均记录在新包中。源包不修改。

### 多距离 HRTF：房间直达声与早期反射

`room-binaural` 可以直接读取一个多距离 SOFA。可用 `room-check` 核对
`hrtf_collection.radii_m`、`reference_radius_m` 和逐层来源计数。
`hrir_directions` 是每层方向数，`source_sofa_sha256` 覆盖整个文件。

```sh
mradm room-check /path/room.json --sofa /path/all-distances.sofa
mradm render -i programme.wav -o binaural.wav --renderer room-binaural \
  --room /path/room.json --sofa /path/all-distances.sofa
```

单文件按 `SourcePosition` 相对监听点的实际距离分组，支持球坐标和笛卡尔坐标。
同一方向可在不同半径重复测量，行可以交错，各层方向顺序可以不同。
每层须有相同的完整方向网格。缺少测量方向、方向重复、无法唯一匹配或参考层声明不一致时会报错。
加载器按参考层顺序同步排列双耳 FIR 和 `Data.Delay`，所有层共用时延保护。

可用全局文本属性 `MRADMReferenceRadiusMetres` 指定参考层。省略时优先使用 1.5 m，
没有该层时用最远层。普通 SOFA 无需额外属性或索引。多距离文件最多 64 层、合计 65,536 个测量位置，
文件和按双精度计的完整 `Data.IR` 各限 512 MiB，单层和单个解压块仍限 256 MiB。
各层须使用一致的 EQ 并已去除公共自由场传播增益和时延，ROOM 会单独计算传播。

`--room-hrir`、`room-check --hrir` 和 `adm_room_config_t.hrir_manifest` 也接受
`mradm.hrtf-collection` v1 的 `distance_index.json`。当前支持 48/96 kHz、双耳
`HRIR_DFEQ100`，索引中的每个 SOFA 对应一个半径，必须具有相同的方向顺序、监听耳序和一个明确的参考层。
加载时验证相对路径、文件长度、SHA-256、实际 SOFA 半径和层间几何；任何一层失败都会拒绝准备。

```sh
build/release/mradm room-check /path/room.json --hrir /path/collection/distance_index.json
build/release/mradm render -i programme.wav -o binaural.wav --renderer room-binaural \
  --room /path/room.json --room-hrir /path/collection/distance_index.json --room-metres-per-unit 1.5
```

直达声使用房间约束后的实际米数：相邻距离层线性加权，与球面三角形的方向权重相乘，
逐耳对齐时延后合成最多六个 HRIR。head-locked 直达声及 extent/divergence 采样点使用同一查询。
精确档和实时档的有效早期反射使用镜像声源到听者的完整路径长度选层，到达方向随头姿变换。
轻量档的早期反射固定使用参考层。
查询半径不采用直达距离，也不采用最后一次反射点到听者的距离。晚场解码固定使用合集参考层。
离线渲染、文件流式渲染和 Scene 流式渲染共用此实现，加载集合后自动启用，无需新增开关。

HRTF 超出集合范围时保持端点层；传播增益和延时仍只按实际距离计算一次。
例如 SkinRLC 九层覆盖 0.2–1.6 m，但房间若限制最小距离为 0.25 m，实际最近位置仍是 0.25 m。
加载器不重新均衡或归一化。
公共保护帧按全部层计算，非直达分支使用相同时间基准，完整 FIR 不按能量截短。

所有层的完整 FIR 驻留内存，整组准备预算为 1 GiB。准备时逐行写入频谱，预算足够时预计算全部层。
预算不足且 FFT 长度不超过 8,192 时，优先预计算参考层，再按半径从大到小预计算其余能容纳的层。
剩余层在查询时按需变换所选方向的双耳 FIR，每个声源的工作区可复用最近 12 行频谱。
缓存未命中会增加 FFT 计算量。精确档和实时档保留全部采样点，轻量档沿用原有窗函数。
若完整 FIR、相位表、参考层频谱、所需的短解码器与准备工作区仍超出预算，加载会失败。
不建立磁盘缓存，处理阶段无文件访问或堆分配。换房固定当前集合，改变集合须创建新会话。
同时传入 `--sofa` 时，索引要求其匹配参考层文件，单文件多距离 SOFA 要求整份文件匹配。

检查 JSON 的 `hrtf_collection` 报告半径、参考层、直达／早期反射／晚场查询策略、逐层来源摘要，以及可选的
`provenance/source_nearfield_quality_report.json`。这些质量记录只用于报告，不触发滤波修改。
`room_hrir_check all-distances.sofa --sample-rate 96000` 或 `room_hrir_check distance_index.json`
扫描全部节点、距离中点和层边界，并保留来源标记。报告中的 `preparation_bytes` 是准备阶段的预算估算，
`precomputed_layers` 和 `on_demand_layers` 分别统计预计算和按需变换的层数。
会话工作区与进程 RSS 另计。实际房间的材料滤波器可能要求比检查工具更大的 FFT。
节点相对 L2 门槛为 `2e-5`，边界两侧 ±1e-7 m 的响应差门槛为 `2e-4`；通过数值检查不等于声学精度或试听认证。

`validate-distance.py` 使用 Release `mradm` 生成距离移动素材并比较集合与参考层。
差异计算按 `room-check` 声明的 HRIR 保护延迟对齐，以补零覆盖两份输出的完整尾声；
原始 WAV 保持不变，真实传播延时及 HRIR 测量时延保留。报告记录原始帧数、保护延迟和比较用的补零帧数。

`validate-reflection-distance.py` 专门比较反射距离选层的修改前后结果：修改渲染逻辑前先运行
`--stage baseline`，重建 Release 后对同一目录运行 `--stage candidate`。两次使用同一集合、输入和
近墙房间，仅反射 HRTF 查询策略变化；工具校验资源哈希、有效语义、声明保护延时和完整尾声。
近墙验证房间的监听点为 `[0.4, 3.0, 1.2]` m，最小距离 0.2 m，负 X 墙各频带吸收率为 0.2，
其余组件从给定房间克隆；原房间和 HRTF 文件均不修改。

```sh
python3 scripts/room/validate-reflection-distance.py --stage baseline \
  --mradm build/release/mradm --room /path/room.json --collection /path/distance_index.json --output /path/new-comparison
# 修改反射查询并重建 Release，再使用相同参数与目录运行 --stage candidate。
cmake --build --preset release --target mr_adm_room_reflection_check
build/release/mr_adm_room_reflection_check /path/new-comparison/room.json /path/distance_index.json
```

路径检查工具输出非零传播增益反射的阶数、完整距离、到达时间、选层和权重，另计零增益和端点钳制数量。
精确／实时档位仍遵守既有更新网格、头姿预算、10 ms 淡化及换房契约。缓存使用钳制后的有效 HRTF
半径，因此同方向且超过最远层的路径可复用响应；传播时间与增益继续保留各自的完整距离。

### 可选的离线打包工具（开发／兼容用途）

以下脚本用于复现或分发旧格式资源包，不是播放或导入 SOFA 的必要步骤。

`prepare-hrir.py` 独立读取 SimpleFreeFieldHRIR / 适用的 GeneralFIR，无需个人研究脚本。
使用现有的 NumPy、SciPy、h5py 环境；只支持双耳、固定监听点、单半径且包围监听点的方向网格。
多半径、变化的监听者、重复方向、网格孔洞、非有限值及超过 v1 完整 FIR 预算的输入会明确拒绝。
不进行逐耳/逐方向归一化，也不按能量截短响应。数据按 `--sample-rate 48000|96000` 离线准备，默认 48 kHz；采样率不同时重采样，FIR 系数按采样间隔
补偿以保留传递增益；`Data.Delay` 的整数、分数及负值都保留。

```sh
cmake --build --preset release --target mr_adm_room_hrir_check
python3 scripts/room/prepare-hrir.py /path/personal.sofa --output /path/new-hrir \
  --check-executable build/release/mr_adm_room_hrir_check
build/release/mradm room-check /path/room.json --hrir /path/new-hrir/hrir.json
```

耳序默认根据监听者坐标下的 `ReceiverPosition` 识别；含糊的数据须显式传 `--ear-order lr|rl`。
`--faces` 可保留原始三角网格（N×3 的 JSON、NPY 或文本；`--faces-index-base 0|1`），否则生成
确定顺序的凸包网格。输出目录必须不存在。工具记录源 SOFA 哈希、依赖版本、耳序和各保护延迟。
重采样及 `Data.Delay` 带来的共同因果保护延迟为 `preprocessing_guard_samples`，运行时查询报告为
`hrir_preprocessing_guard_frames`；它与 HRIR 插值、传播、材料和处理 FIFO 的延迟分别记账。

原生 `room_hrir_check` 对全部测量节点执行实际 Rust HRIR 查询，验证幅度和时序重建，相对 L2
门槛为 `2e-5`。传入 `--check-executable` 才会生成通过的 `node-validation.json`；仅成功打包
不代表节点回归、声学或实时容量已通过。固定依赖版本生成一份资源后，将同一字节分发给各平台。

Python 回归：`python3 -B tests/unit/room_hrir_prepare_test.py build/release/mr_adm_room_hrir_check`。
CMake 可用 `MR_ADM_ROOM_PREP_PYTHON` 指定已有环境，避免另外创建依赖缓存。

房间加载支持 `hybrid-shoebox-v1`、CPU 分区房间 `hybrid-shoebox-v2` 和按声源位置追踪的 `hybrid-shoebox-spatial-v1`。HRIR 使用 `delay-aligned-v1`。新算法必须实现不可变准备、会话处理、
确定尾长、reset 与双实例切换契约，并提供各平台相同资源/事件的逐位回归。

性能探针 `room_bench` 新增 `--hrir SOFA_OR_MANIFEST`，支持原生 SOFA、预处理包和距离集合。
`--scenario distance-ramps` 在 0.2–1.6 m 间做连续径向运动，同时更新头姿；`all` 保留原场景并加入此场景。
输出包括均值、p95/p99、截止时间超限次数、HRIR 准备字节数。macOS 的 RSS 为进程累计峰值，Linux 为周期采样；
若需要分别归属每个场景的 RSS，应将各场景放到独立进程。计时排除资源准备，正式性能证据不启用内层 profiling。

## 阶段剖析与历史 Linux 复测工具

复用现有 Cargo / CMake 构建缓存，使用 Release `room_bench`。可选的 `room-profile` Cargo
feature 启用固定大小的跨线程阶段计数器；普通构建不读计时器、不更新计数器。阶段耗时是
各调用的墙钟时间之和，包含嵌套与并行重叠，不能相加作为 CPU 时间。`worker_roundtrip`
与 `worker_execution` 的差包含排队、唤醒与交接；`session_process` 减 `canonical_block`
包含输入控制、校验和状态查询。只在没有正在运行的 DSP 调用时 reset / snapshot。

定位偶发慢调用时，使用 `room-trace` feature 构建 Release `room_bench` 并追加 `--trace`。
它包含 `room-profile`，但关闭 HRIR / 响应 / 滤波器等内层算术计时，保留声源任务组、单个
声源任务、晚场和线程交接阶段。计数按工作线程分开存放，以减少计数器自身的跨核争用。
Linux 64 位、macOS 和 Windows 同时记录执行线程 CPU 时间；Windows 使用 `GetThreadTimes`
的用户态＋内核态计数，单位为 100 ns，但实际更新粒度可能较粗，不能据短阶段的零值认定没有计算。
其它平台以 `thread_cpu_available=false` 标注。原生时钟只在诊断示例中，DSP crate 仍禁止 unsafe。

沿用已有的 `--target-dir`、`--target` 和 Rust 构建参数，只增加 `--features room-trace`，然后运行：

```sh
"$ROOM_TRACE_BIN" "$ROOM_JSON" 11250 512 32 469 --trace > room-call-trace.jsonl
```

每轮预分配并触碰调用记录内存，运行后保留最慢 32 次调用的 block、切换阶段及墙钟 / CPU
阶段计数。`--trace` 必须显式启用，普通 Release 构建会拒绝该参数。CPU 时间同样存在嵌套
重叠；任务组驱动线程的 CPU 时间不包含其它线程，因此墙钟与驱动线程 CPU 的差不能直接
等同于系统抢占。应结合 `voice_render` 等任务计数分析。诊断会改变时序与 RSS，结果只能用于
定位；容量和设备通过结论必须来自无插桩运行。需要内层墙钟细分时，单独使用 `room-profile`。

`room_stages ROOM_JSON [ITERATIONS=2000]` 输出单声源各阶段的平均耗时 JSON。
版本 2 新增 `supported_direct_target_us` / `supported_early_target_us`：预先生成八个不同头姿的
完整响应，按实际结构支持长度构建目标；每轮推进卷积时钟，计时只包含目标更新，排除响应生成
和卷积处理，先预热 32 轮。支持长度另列于 `direct_support_taps` / `early_support_taps`。
原 `stereo_target_us` 仍保留整条 FIR、同一采样点替换目标的微基准，二者不可混为同一负载。
`room_bench ROOM_JSON [CALLS=384] [FRAMES=256|512] [SOURCES=1|16|32] [SWITCH_PERIOD_CALLS=0]`
可指定声源数，缺省遍历三种数量。切换周期为 0 时只切换一次，非零时交替切换两个已准备的房间，
周期必须容纳预热、过渡和排尾。会话实例的分配与排队耗时单列为
`preparation_outside_dsp_seconds`，不计入单次 DSP 期限；进程 CPU 仍包含这部分工作。
这仍是内核压力测试，不模拟设备回调或异步准备线程。

关闭 `room-profile` / `room-trace` 并重新构建后才运行正式容量测试。例如，`ROOM_BIN` 指向现有 Release
可执行文件，`ROOM_JSON` 指向固定资源：

```sh
python3 scripts/room/benchmark-linux.py "$ROOM_BIN" "$ROOM_JSON" /path/to/new-sweep \
  --workers 8 1 4 16 32 --repeats 3 --blocks 384
python3 scripts/room/benchmark-linux.py "$ROOM_BIN" "$ROOM_JSON" /path/to/new-long-run \
  --workers 8 --repeats 3 --blocks 11250 --frames 512 --sources 32 --switch-period 469
```

每种状态分别输出静态、连续头姿、连续头姿加房间切换，以及连续头姿加位置斜坡四个场景。
位置斜坡场景（`source_ramps`）每次调用让每个声源在各自的偏移处开始一段覆盖整次调用的斜坡，
`distinct_event_offsets` 为每次调用的不同偏移数；用 `room-profile` 构建时另输出
`voice_segments`（声源分段数）及每声源每块的平均值，普通构建为 `null`。11250 次 512 帧调用对应
每个场景 120 秒音频；469 次调用约为 5 秒。脚本串行运行各组，保存可执行文件与清单哈希、
CPU 配额、允许的核心、限流/压力快照及子进程 CPU、缺页、上下文切换增量。
输出目录必须不存在；不要同时运行构建或其他基准。系统/cgroup 计数也可能包含其他进程，
不能直接把系统总量归因于 DSP，更不能把内核期限超时报告为设备欠载。

## 全向声学检查与校正包

`room_omni` 用理想全向单位脉冲接收器驱动同一房间内核，导出直达、早反射和晚场三个
独立通道。它不使用个人 HRIR；全向接收器的 40 帧因果保护延迟写入探针元数据。完整响应
参与分析，临时 PCM 每测完一个位置就删除。

```sh
cmake --build --preset release --target mr_adm_room_omni
python3 scripts/room/check-acoustics.py --probe build/release/mr_adm_room_omni \
  --room /path/reference/room.json --output /path/acoustic-report.json
```

对非参考位置的点声源，可在同一命令上指定
`--positions scripts/room/object-evaluation-positions.json`。该文件覆盖六个方向，每个方向分别取
0.70、2.10 和 2.70 m。每个位置的报告同时给出 220–1600 Hz 内中心频率的十二分之一倍频程电平和峰谷差，
以及 10、12.5、16 kHz 的补充分带 EDT、T20、T30。比较房间版本时使用同一组位置和源增益。
原有 `passed` 仍按三分之一倍频程频响、至 8 kHz 的 T20、早反射和通道差计算。

缺省使用 `reference-positions.json` 的 22 个参考位置和 6 个补点。T20 按 EBU Tech 3276
§2.3 的 −5 至 −25 dB 区间计算；T30、拟合 R² 和分析滤波器的衰减时间另行保留。
采用十进制中心频率 `1000·10^(k/10)`，同时检查体积标称 Tm 与各点测得 Tm 的容差；
160/200 Hz 边界保留既有的 0.05 s 更严限制。相邻频带差、15 ms 内 1–8 kHz 连续频带
反射（含重合路径相干叠加）及 50 Hz–16 kHz 频响采用
BS.1116-3 与 EBU 3276 规定的交集。报告同时给出资源完整性和独立的声学通过状态。
测量限定在清单给定的几何/监听点，并预先采用固定的 `r / 2.1 m` 声源电平校准；原始未校准
频响、分支能量也输出。频响使用全部参考位置共同的参考电平，不按各方向拟合或归一化增益。
同时保留既有标准的逐曲线参考电平检查；这只是分析量，没有修改实际响应或声源增益。
这些检查不包含真实房间、背景噪声、耳机或完整标准认证。

`reference-corrected-v1.json` 是新资源 `reference-7x6x3.2-corrected-v1` 的制作定义。
它要求冻结模板的精确晚场组件哈希；原冻结包保持原样。`template-orthogonal-mix-v1`
对全部世界方向 FIR 使用一个共同的 Householder 正交变换，变换前后每个时刻的方向总能量
相同（浮点误差单列），再施加共同的指数包络及全局晚场发送量。它保留所有采样点，既不
针对声源方向/耳朵作增益归一化，也不削除反射路径。所有修改均在离线制作阶段，运行时
仍使用现有 `hybrid-shoebox-v1`。

```sh
python3 scripts/room/generate-room.py --template-package /path/reference/room.json \
  --definition scripts/room/reference-corrected-v1.json --output /path/reference-corrected-v1
build/release/mradm room-check /path/reference-corrected-v1/room.json --hrir /path/reference/hrir.json
python3 scripts/room/check-acoustics.py --probe build/release/mr_adm_room_omni \
  --room /path/reference-corrected-v1/room.json --output /path/corrected-acoustics.json
```

完整分发需要绑定的 HRIR 时加 `--include-hrir`。生成一次后分发同一份资源字节；清单记录
定义、工具、模板哈希以及 NumPy/SciPy 版本。既定条件下的结果见
[校正包声学报告](../../docs/architecture/ROOM_CORRECTED_ACOUSTIC_VALIDATION.json)，其中包括
所有 T20/T30、R²、频响和反射数据；不能外推到任意位置、距离或实际耳机。

## 无 GUI 设备与 OSC 验收

```sh
cmake --build --preset release --target mr_adm_room_scene_benchmark
build/release/mr_adm_room_scene_benchmark --list-devices
python3 scripts/room/device-probe.py --probe build/release/mr_adm_room_scene_benchmark \
  --room /path/reference/room.json --other-room /path/variant/room.json \
  --device 'exact output device name or ID' --seconds 1800 --sources 32 --output /path/new-device-evidence
```

R3 G 起探针是 `mradm-ffi` 的 Rust example。从 Release 配置构建探针，CMake 将可执行文件以原名复制到
构建目录（多配置生成器使用 `<build>/Release`）。探针使用 CPAL 采集输入设备或所选 WASAPI 输出的回环。
驱动器以 100 Hz 发送 PoseBridge v3 OSC 数据，探针使用实际接收器应用头姿，约每 5 秒切换
一次房间。测试信号为确定性宽带噪声，会按会话音量实际播放；缺省 `--volume 0.1`，不改
系统音量。名称/ID 必须唯一匹配当前设备，不会在选择失败时静默改用另一设备。
`--device null` 可先检查调用链；它不构成真实设备验收。
`--quality exact|realtime` 显式选择档位，缺省仍为精确档。`--source-ramps` 让每个声源
每 512 帧提交一次持续 512 帧的位置斜坡，各源事件偏移不同；它会与头追和换房同时运行。
两项配置都写入证据，避免把静态声源或精确档结果误作实时档的密集运动验收。
`--single-room-switch` 只在开头请求一次换房，之后保持房间固定，用于隔离周期换房的影响。
Windows 发送线程使用独立高精度等待定时器，采样时间按 10 ms 逻辑时钟递增，主机时间另行记录。
接收包数须达到素材时长 × 100 Hz 的 99%，应用比例也须达到 99%，并且没有拒包、丢包或发送错误；
仅把低频率收到的包全部应用不能通过。原生探针在素材结束后继续更新头姿、完成排尾，停止请求新房间。

记录包括有效/预期输出帧、EOS、错误、欠载事件、每秒 RSS、控制调用及接收至应用时间分布、
输出回调间隔和队列深度。录音、计数和时序缓冲在准备时分配并预触碰；音频回调只写入固定
缓冲。后半段 RSS 斜率和完整时间序列均保留，需结合有界状态与零分配回归判断资源增长。
欠载计数表示应用可观察到的输出回调供数不足；它不覆盖驱动未上报的硬件故障或模拟输出失真。

可添加 `--capture 'BlackHole 16ch'` 指定虚拟输入，或在 Windows 添加 `--capture-loopback`
使用所选 WASAPI 输出端点回环。回环按端点混音采样率采集，将前两个声道保存为立体声，
单声道端点复制到左右声道。每分钟保存一个一秒测量窗口，分析工具会将两个窗口转换到共同采样率。

```sh
python3 scripts/room/analyze-loopback.py /path/new-device-evidence/recordings \
  --output /path/new-device-evidence/loopback-latency.json
```

分析要求足够的相关度和唯一相关峰。输出测量起点为输出回调 PCM，终点为输入回调 PCM；
不包含传感器、OSC 接收、渲染计算及预渲染队列。时间戳来自回调入口，不是硬件采样/呈现
时间；报告的不确定度下限包含输入/输出最大回调周期与一个样本，驱动时间戳约定、时钟漂移、
重采样及调度误差仍未校准。虚拟回环、软件队列或内核 257 帧结果都不能作为传感器到耳机
的物理延迟。回环设备若静音/电平为零，结果会缺少有效相关窗，不能算测量通过。

文件流式渲染可通过独立的 Release 探针（R3 G 起同为 `mradm-ffi` 链接岛的 Rust example）验证正式 `MonitorSession` 路径，包括 ADM 导入、
PCM 文件解码、后台渲染、监控处理和真实音频设备：

```sh
cmake --build --preset release --target mr_adm_room_file_device_probe
build/release/mr_adm_room_file_device_probe programme.wav \
  /path/reference/room.json /path/variant/room.json 'exact current output device ID'
```

该探针固定为实时档，直接以 100 Hz 调用头姿 API，每 5 秒请求换房，并播放至文件及房间
尾声排空。它报告实际帧数、欠载、控制请求、峰值电平、RSS 和诊断，不计算传感器延迟。
文件监控的 `ended` 表示生产端 EOS；验收还需等待输出环形缓冲排空并核对完整帧数。

## Windows 96 kHz 零超时门槛

开发与常规正确性检查默认在本地进行。Windows 优先指性能筛选顺序：
计时前补齐必要的原生构建与烟测，然后先在 Windows 做完整会话性能短测。
使用独立、无 `room-profile`／`room-trace` 的 Release `room_bench`，完成全部构建后运行：

```powershell
python scripts/room/benchmark-windows.py --binary CANDIDATE.exe `
  --baseline-binary BASELINE.exe --room ROOM96.json --hrir COLLECTION `
  --output NEW_SHORT_EVIDENCE_DIR --calls 1024 --frames 512 --sources 32 `
  --workers 8 --quality realtime --scenarios ramps distance-ramps --repetitions 1
```

核对候选的两份结果均为原生 96 kHz、完整 1024 次调用，且 `deadline_misses=0`。
常规短测模式只记录结果，其退出码不代表零超时通过。上述任一运动短测失败即停止该候选，
不继续 macOS 性能矩阵或长测；修改形成新候选后仍从 Windows 短测开始。
隔离链路的测试不能替代完整会话短测。只有通过上述门槛，才可运行正式长测：

```powershell
python scripts/room/benchmark-windows.py --binary CANDIDATE.exe `
  --baseline-binary BASELINE.exe --baseline-calls 1024 `
  --room ROOM96.json --hrir COLLECTION --output NEW_EVIDENCE_DIR `
  --acceptance --host-note "Normal desktop applications; no concurrent build or benchmark"
```

候选固定 8 workers、32 源、512 帧、96 kHz、realtime；位置和距离运动各 3 轮，每轮
22,500 次计时调用（另有 32 次预热），总计 135,000 次。任何一次超过 `512 / 96000` 秒即失败。
短基线按轮交替执行并单独记录，不与长轮合并计算 p99。省略 `--baseline-calls` 可令基线同样长测。
在正常桌面环境下运行，保留日常应用和后台服务。脚本记录每轮后台 CPU 与供电状态，
不要求完全空闲，不设 CPU 百分比门槛；正常后台负载不会使超时结果失效。
避免额外并行构建或其他基准干扰对照，人为压力负载另行标注。失败报告仍完整保存，退出码为 1。
报告版本 3 使用 `host_note`／`host_before`，移除旧的空闲合格标志；`--idle-note` 仍作为兼容别名。

常规矩阵可用 `--sources 1 16 32 --scenarios static pose switch ramps distance-ramps`
和 `--repetitions 3`；均值、p99、最大值、超时和峰值工作集按独立进程保存。
频繁换房作为观察项，另行记录换房频率和调用数，不承诺零超时，也不因该项超时停止
固定位置／距离运动验收。已有换房超时记录保留，数值与时序等正确性要求不变。
原始个人 SOFA、集合及主机路径留在私有证据目录，不提交到仓库。

### 房间坐标自动映射

省略 `--room-metres-per-unit` 时，归一化位置按房间各轴可用长度映射，原点位于听者，
正负 1 位于保留边界留距后的墙面。显式正数保留固定米数比例。C ABI 的
`adm_room_config_t.metres_per_unit=0` 选择自动模式。
见 [映射语义与验证](../../docs/architecture/ROOM_COORDINATE_MAPPING.md)。

### 将逐箱测量打入原生房间包

```sh
python3 scripts/room/package-speaker-calibration.py --room /path/original/room.json \
  --profiles /path/measured-profiles --mradm build/release/mradm --output /path/calibrated-room
```

输入为对应采样率的三份 `mradm.offline-speaker-calibration` 配置和实测 LFE FIR。将生成的 `room.json` 直接传给 ROOM 或选择为监听房间。完整音箱布局在引擎内施加一次校准；将已做过逐箱校准的 PCM 复送时选用原始房间包。[原生校准的几何、时序和 FIR](../../docs/architecture/ROOM_TREATED_REFERENCE.md#固定虚拟音箱校准)

对已有的正前方参考校准包，可在布局标称方向（22.2 为 ±45°、仰角 −30°）分别测量两只低音箱。工具以房间参考距离摆位，受墙面留距约束。以头部中心全向接收器测量中置和两只低音箱，按各自 20–120 Hz 粉红噪声响应拟合因果 FIR，再在 40–100 Hz 内对齐相位。输出是独立房间包，清单记录逐箱位置、实测分带电平和延时。自定义实测摆位也可通过版本 2 的 22.2 离线配置提供 `spatial_lfe`，每个标签含 `azimuth`、`elevation`、`distance_metres` 和 `fir`。

```sh
python3 scripts/room/package-speaker-calibration.py --room /path/calibrated-room/room.json \
  --spatial-lfe-probe build/release/mr_adm_room_omni --mradm build/release/mradm --output /path/spatial-room
```

### 双耳中置与镜像声源检查

脚本向 22.2 布局的中置、前方和侧方镜像音箱送入等幅脉冲，也测量前置两箱的同相输入。每次 Release 离线渲染都须输出全部输入帧和当前 22.2 会话的尾声。报告按 500–2000 Hz 粉红加权功率比较对称接收器的两耳。正视时，两侧音箱须各自偏向近耳。对镜像声源与镜像朝向，同时检查耳间差的有符号平均，以及交换左右耳后两组绝对电平的差值。`--limit-db` 默认为 0.1 dB，两项均须通过。

`--turn-degrees` 默认为 30°。向左右转头时，中置声源的耳间差须相对正视结果分别向右、向左移动。角度超过 135° 时，两侧音箱须转到各自原先的对侧耳。设为 0 可只测正视。可选的 `--hrir` 单独报告指定听者的结果，通过判定采用对称接收器。

```sh
python3 scripts/room/check-binaural-balance.py --room /path/calibrated-room/room.json \
  --mradm build/release/mradm --output /path/balance.json
```

已有方向平衡参数的试听包可用 `direction_mix.py` 从上一版 FIR 重建晚场。工具核对输入 FIR、方向表的摘要以及矩阵的声压与能量守恒条件。输出摘要可与交付包的 `late` 资产核对。

```sh
python3 scripts/room/direction_mix.py --input /path/previous/late.f32 \
  --directions /path/previous/late-directions.f64 --sample-rate 48000 \
  --settings /path/balanced/controls-final.json --output /path/rebuilt/late.f32
```
