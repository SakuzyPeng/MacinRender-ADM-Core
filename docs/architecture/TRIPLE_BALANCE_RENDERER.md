# Triple Balance 渲染器

Triple Balance 是独立于 SAF VBAP 的房间坐标渲染后端。
本次拆分保留既有点源、尺寸、bed 和 WAV 输出行为；旧 `room-compat` 名称及
`--speaker-panner` 入口不保留别名。原有冻结 fixture 与历史研究证据目录保持原名。

## 使用

```sh
./build/release/mradm render -i input.wav -o output.wav \
  --renderer triple-balance --output-layout 9.1.6
./build/release/mradm layouts --format wav --renderer triple-balance
```

C++ 使用 `RendererSelection::triple_balance` 或 `create_triple_balance_renderer()`；
C ABI v1.43 使用 `ADM_RENDERER_TRIPLE_BALANCE = 7`。
GUI 批量渲染通过相同的能力查询和枚举显示 Triple Balance。`auto` 的原有选择策略不变。

[8.1.4.4 三层布局](WINDOWS_STATIC_BED.md)在 Standard 和 D 模式中都包含独立的四个底部声道和后中声道。

## 扬声器几何

`standard` 保留参考房间和既有 PCM。选 `apple` 使用项目内置的 CoreAudio 方位角和仰角，在 macOS、Windows 上均可使用。另可选择四套 [Windows 方向预设](WINDOWS_SPEAKER_GEOMETRY.md)，包括 9.1.6 和 22.2 的已测声道。实测布局复用与 EAR、SAF 相同的 [JSON 模板与文件选项](../guides/CLI_USAGE.md)。桌面端批渲染可同时选择 Triple Balance 模式和扬声器几何。

```sh
mradm speaker-geometry-template 7.1.4 > speakers.json
# 按实测摆位修改 speakers.json 中的 azimuth 和 elevation
mradm render -i input.wav -o output.wav --renderer triple-balance --output-layout 7.1.4 --speaker-geometry-file speakers.json
```

对象的 XYZ 是矩形房间坐标。例如 7.1.4 的左前角对应标称方位 +30°。渲染器把房间节点与同一声道的标称方向、实际方向配对。它用标称方向的凸包划分三角区域，在每个区域内将对象方向从房间换算到标称声学方向，再按实际扬声器方向换回参考房间。这个换算保留原点及 `max(|X|, |Y|, |Z|)`。7.1.4、9.1.6 没有下层，换算到地平线下的方向投影回水平面。没有实体音箱的极点仅辅助坐标换算，不增加输出声道。导致区域退化或交叠的摆位会报错，Scene 切换失败时保留当前渲染器。

换算只作用于对象位置目标，发生在原有平滑、量化和尺寸计算之前。对象尺寸、控制时钟、去相关、7.1.2 bed 和 LFE 路由均沿用原模式。只更改摆位时不会调整距离、延时或电平，也不修改输入 ADM。选择非标准几何后，语义报告会列出实际扬声器方向，每个 Cartesian 事件分别记录原始 `target_xyz` 和换算后的 `reference_room_target_xyz`。非标准几何是本项目的扩展，参考 PCM 对照仍以 `standard` 为准。

## D mode

`--triple-balance-mode standard|d` 选择模式，默认 `standard` 保留现有行为。
D mode 提供相干的对象尺寸分配：固定房间几何、尺寸核积分与边界贡献、按半径混合点源和
尺寸增益；尺寸分支不经过四路去相关滤波。位置和尺寸经过受控量化，元数据以 512 帧推进，输出增益
以 1536 帧插值，并包含相同长度的启动渐入。它是本项目的可选模式，不声明与外部产品完全等价。

```sh
./build/release/mradm render -i input.wav -o output.caf \
  --renderer triple-balance --triple-balance-mode d --output-layout 9.1.6
./build/release/mradm render -i input.wav -o output-222.caf \
  --renderer triple-balance --triple-balance-mode d --output-layout 22.2 --lfe-routing split-power
```

支持范围为 **48 kHz、9.1.6、8.1.4.4 和实验性 22.2 离线渲染**，沿用独立绑定的 Cartesian 等尺寸对象和标准单个
7.1.2 bed 输入限制。`spread=none` 忽略尺寸，仍保留 D mode 的时间规则。7.1.4、实时监听和
Scene 流尚未提供 D mode；不支持的组合明确返回错误。标准模式的布局和实时功能不变。

22.2 在项目现有 22 个全频节点上直接渲染 ADM。Z=-1/0/1 对应下／中／上层，下层仍为前方三点的
Y 投影。D mode 将 Z 映射到 [0,1]，每半层使用 75 个位置量化区间，确保中层位置可精确表示；
高度权重关于中层对称，边界项增加地板贡献。空间目标保持单位功率；输出仍经过时间插值和启动渐入。
这是本项目对 D mode 的三层扩展，9.1.6 的参考精度结论不外推到 22.2。

两个 LFE 不参与空间积分，也不从 Objects 合成低音。`--lfe-routing split-power` 将唯一源 LFE
以每路 `1/sqrt(2)` 分给两路，平方和为 1，包含同样的启动渐入。GUI 新选 D mode + 22.2 时预选
等功率分配，仍可手动改回 direct；CLI／C ABI 通过既有 LFE 选项显式指定。

Rust 内核位于 `mradm-dsp::triple_balance::d_mode`。两种布局按需初始化各自固定积分格点，9.1.6
约 87 KiB、22.2 约 132 KiB，在所有会话之间共享；
每次渲染仅保存独立的控制状态，不保存整轨 PCM 或逐采样增益表。任意输入分块、裁剪预热和重复使用
prepared 数据保持一致。内部数值通过私有 FFI 接入现有读写、计量、取消和输出后处理流程。

C ABI v1.45 新增 `adm_render_options_set_triple_balance_mode`，既有结构体和枚举值保持不变。
能力 JSON 的 `modes` 列出各模式布局、采样率和实时能力；GUI 批量渲染据此展示模式及有效布局。
生效语义报告使用 `profile=triple-balance-d-v1` 或 `triple-balance-d-222-v1`，记录模式、空间模型、
两种控制时钟及 22.2 的 LFE 路由。22.2 的 D mode 报告不引用标准模式的去相关滤波或立方体积分系数。

## 支持范围

- 输出 7.1.4、9.1.6、8.1.4.4，以及项目自有的实验性 22.2 扩展。
- ADM Cartesian Objects；标准单个 7.1.2 DirectSpeakers bed 采用固定参考路由。
- 文件元数据允许同一 512 帧控制块内多次更新；时间非递减，同采样点按文件顺序处理。
  每块消费其中全部事件，以最后一条的位置／尺寸作为本块控制目标；首块也采用此规则。
  控制网格、平滑和块内增益插值保持原样，语义报告以 `control_target` 标明每块选中的事件。
- 非零尺寸限已验证的 48 kHz、等尺寸 `width=height=depth`、size ∈ [0,1]。
  22.2 全路径要求 48 kHz。对象来源语义与时间限制仍按原有校验执行。
- `--speaker-spread-mode auto` 使用尺寸内核，`none` 明确忽略尺寸。
- 支持预设及实测扬声器几何。拒绝 MDAP、额外平滑、自定义 bed 路由、HOA、
  positionOffset、channelLock、divergence、screenRef、headLocked 和其他未验证组合。
- 支持离线窗口渲染及重复使用 prepared metadata。有状态尺寸分支从第 0 帧预热，
  窗口之外的音频不写出、不进入该窗口计量。实时流通过同一块处理内核输出 PCM。
- 保留 speaker re-render WAV profile：7.1.4 按 WAVE mask 重排；9.1.6 保留原生声道序、
  WAVEFORMATEXTENSIBLE mask 0，不写 ADM；需要显式 CoreAudio 9.1.6 布局时使用 CAF。

详细参考行为与数值验证见 [等尺寸内核](DAR_NATIVE_SIZE_ALIGNMENT.md)、
[对象语义](DAR_OBJECT_SEMANTICS.md)、[bed 语义](DAR_BED_SEMANTICS.md)、
[22.2 扩展](ROOM_222_EXTENSION.md)。更名不扩大这些证据的适用范围。

## ADM 增益与静音

离线渲染和文件流式渲染应用 ADM 原生 `audioObject` 增益与静音，以及 Objects / DirectSpeakers
的 `audioBlockFormat` 增益；线性值和 dB 值均使用导入后的线性系数。缺省增益为 1。
对象输出级叠加原生对象增益、用户策略增益、块增益及实时编辑增益，各项只应用一次。
用户策略显式指定 `mute=false` 时可解除原生静音；原生零增益仍保持为零。

块增益按文件 `rtime` 的采样点更新，不取整到位置／尺寸的 512 帧控制网格。同采样点的最后一条
块元数据生效。Objects 的增益使用既有 `jumpPosition`、显式插值长度或默认插值长度，并在下一块
或已声明的块时长处截短插值；DirectSpeakers 块增益在起点直接切换。首条增益事件前为单位增益，
事件结束后保持最后目标；对象起止时间和块时长仍不用于门控 PCM 或重置滤波历史。

所有电平作用于固定 bed 路由或对象干声／尺寸混合之后，静音期间继续推进尺寸滤波。
standard 模式、D 模式及实验性 22.2 都使用这项电平语义；各模式原有采样率和输入限制保持适用。
文件流式渲染的实时电平斜坡、尺寸切换与检查点跳转复用同一块增益时间线；仅生成当前处理块的
包络，不展开整轨逐采样增益缓存。语义报告将原生增益／静音标为 `used`，以 `gain_event_sample`
区分电平更新时间和空间控制时间。

这是对 C++ `bdc0a30` 冻结参考中忽略原生电平行为的有意调整。历史空间、路由、拒绝条件和时间
报告继续对照原始夹具，电平字段另做明确断言；PCM 回归覆盖原生／用户增益叠加、dB 导入、静音、
插值、同采样点更新、尺寸滤波恢复、窗口裁剪和文件流式跳转。

## 实时监听与编辑

`open_stream()` / 既有 `adm_monitor_*` 支持播放、暂停、循环、后端切换与精确跳转。
GUI 在“系统空间音频”的渲染床后端中提供 Triple Balance，布局为后端与平台设备能力的交集。
传输条的循环按钮重复整段素材；C API 还可设置任意帧区间。
`7.1.4`、`9.1.6`、实验性 `22.2` 沿用上面的输入限制。扬声器输出的头部空间化由系统完成。

- 流按 1024 帧渲染、512 帧更新控制目标，以 FIFO 适配任意请求长度；末块仅输出有效帧。
  同块多事件一次消费完毕，不把剩余事件积压到后续控制块。
  无实时过渡的输出及固定覆盖后的跳转与对应离线浮点 PCM 一致，监听输出级的淡化／系统空间化另计。
- 对象及 bed 声道的实时增益使用 20 ms 斜坡，作用在各对象干声与尺寸混合之后；静音不重置滤波器。
- 等尺寸编辑复用 `extent_scale × extent_{width,height,depth}_scale`，三轴有效倍率必须相同。
  源尺寸乘倍率并限幅到 [0,1] 后进入现有平滑与量化；源 size=0 保持点源。
  过零的点源／尺寸路径转换以一个控制块淡化，已有非等轴编辑不会被自动改写。
- 未支持的覆盖整批拒绝，C API 返回错误，GUI 保留上次有效声音并显示原因；失败 revision 不被确认。
  diffuse、divergence、headLocked=true 及 bed 尺寸覆盖不在实时编辑范围内。
  带 diffuse 的尺寸对象被缩成纯 diffuse 点源时仍按原有输入校验拒绝。
- 尺寸跳转使用最多 32 MiB 的会话内 DSP 快照，约每秒保存一次，LRU 淘汰并优先保留最近跳转／循环起点。
  不保存整轨 PCM、不写磁盘缓存；快照只含固定大小滤波／控制状态，不复制事件表。尺寸对象的点源备用路径逐块推进，不额外展开全曲增益时间线。
  倍率变化清除旧快照；增益和静音不使其失效。连续编辑的历史状态不作为静态倍率的离线参考快照。
- 没有有效快照时从第 0 帧预热。预热在控制锁外执行，可被更新的跳转或停止取消。
  后端热切换先应用编辑再后台预热，旧流继续输出，新流追齐后交叉淡化。

`mr_adm_triple_balance_stream_tests` 覆盖逐样本参考、倍率 policy、过零、静音恢复、缓存淘汰及非对齐跳转。
Release 的 `mr_adm_triple_balance_monitor_benchmark [9.1.6|9+10+3]` 使用 13 路合成 PCM
（7.1.2 bed、两个尺寸对象和一个点源）经 null 音频设备按实际时钟循环监听 60 秒，输出 RTF、
首次／缓存跳转耗时、underrun 和 macOS 内存峰值。它不代替物理设备或高对象数素材的验收。
R3 G 起它是 `mradm-ffi` 的 Rust example（`cmake --build <build> --target mr_adm_triple_balance_monitor_benchmark`
在 Release 配置运行），null 设备由 Rust 时钟线程每 10 ms 拉取一次。迟到时按累计帧时钟补齐，冷跳转在新打开的流上计时。

## Scene 流（C ABI v1.44）

`adm_create_scene_stream` 和 `adm_scene_stream_switch_backend` 现在接受
`ADM_RENDERER_TRIPLE_BALANCE`。输出布局为 `7.1.4`（`4+7+0`）、`9.1.6`、`8.1.4.4`、
`22.2`（`9+10+3`），PCM 顺序与对应 renderer 的内部布局一致。既有 `adm_scene_output_*`
可绑定 null 或平台支持的系统空间音频设备；设备支持范围仍由平台决定。

Scene 接收 canonical 有效状态，不经过文件输入的 ADM 兼容准备和 `rtime` 时间轴转换。
`linear_gain` 和 `active` 在对象干声／尺寸混合后生效，静音继续推进滤波历史。
位置、等尺寸和音量各自维护 ramp；事件在 `offset_samples` 开始，显式 ramp 优先于
`object_smoothing_frames`，jump 按 Scene 契约立即更新。更新一个字段不延长其它字段的
ramp。多次更新可以位于同一控制块甚至同一采样点，按提交顺序处理。

此路径不使用文件渲染的 512 帧事件取整及位置／尺寸平滑。两者复用空间算法和滤波系数，
动态输出不承诺与文件渲染逐样本相同。四路滤波逐样本推进，保留内部延迟但无额外分块延迟；
连续 512 个低于既有阈值的输入采样触发静音退出，最后 32 个采样淡出。尺寸归零后重置
尺寸滤波历史；纯点源不引入尺寸滤波。generation/epoch 重建清空历史，EOS 截在媒体终点。

- 非零尺寸、bed、22.2 要求 48 kHz 输入；7.1.4/9.1.6/8.1.4.4 纯点源可使用 Scene 的 8–192 kHz
  输入范围。输出采样率由既有 Scene 重采样路径处理。
- 7.1.4/9.1.6 坐标 X/Y 为 [-1,1]、Z 为 [0,1]；8.1.4.4 和 22.2 的 Z 为 [-1,1]。
  尺寸要求三轴相等且在 [0,1]。沿用当前尺寸语义：diffuse 只允许 0，或非零尺寸上的 1；
  它不作为独立的干湿混合旋钮。`spread=none` 显式忽略尺寸与 diffuse 并记录诊断。
- bed 必须包含一组完整的十个标准 7.1.2 通道。RC、BS.2051 和现有 DAW 别名经公共
  标签规范化映射到固定路由；PCM 按 element ID 绑定，描述符可乱序。单个 LFE role 的空标签
  按 LFE1 解释。重复／缺失标签、多 bed 身份及显式 bed 位置覆盖被拒绝。
- MDAP、SOFA、非等尺寸、divergence、channelLock、screenRef、headLocked
  等未支持组合严格报错；不会回退到其他声像算法。配置错误同步返回；worker 中发现的
  不支持状态通过 FAILED 状态与结构化 backend diagnostic 报告。
- 后端切换保持现有输出声道数和采样率限制，并使用 2048 输入帧交叉淡化。
  候选拓扑或有效状态不兼容时保留当前后端。每个 renderer 调用先校验完整输入，拒绝时
  不修改该次调用的输出和 DSP 历史。

Scene 的三角函数与衰减幂函数使用已有 libm crate 的可移植实现，文件路径保持原算术。
固定积分格点约 64 KiB，在创建时准备并由会话共享，避免尺寸 ramp 逐样本重复积分。
Rust 数值 session 仅持有各元素的控制／滤波状态，不保留历史事件或整轨 PCM；每个
worker slice 调用一次数值 Mixer，处理和 reset 不分配。generation 建立和帧控制暂存属于
允许分配的控制编排；编排迁入 Rust 后仍按此范围区分。共享 Scene FFI 直接借用本次调用的
PCM 记录，不再逐块分配临时视图数组，也不把样本引用保留到后续调用。
Scene C API/设备测试及 `mradm-dsp` / `mradm-render` 的 Rust `live_triple_balance` 测试
（原 C++ `mr_adm_live_triple_balance_tests` 于 R3 B 删除）覆盖固定路由、拒绝原子性、独立 ramp、静音恢复、任意分块和现有静态尺寸内核对照。
跨平台矩阵新增 `scene-triple-balance-*` 用例，涵盖三布局、尺寸过零、重采样、generation、
epoch 与 VBAP 热切换；一致性结论以实际执行平台的结果为准。

### 本次验证（2026-10-07）

macOS arm64 Debug 全部 72 项 CTest、macOS Release 定向 3 项、Linux arm64 Release 定向与
Rust 4 项、Windows x64 canonical Release 定向与 Rust 6 项均通过。新增 32 个 Scene PCM
结果在三平台逐位一致；Windows replay 工具 28 项测试通过，原有矩阵参数保持冻结。

60 秒 Release null 输出使用 7.1.2 bed、两个持续移动／变尺寸对象和一个点源，共 13 路输入。
RTF 单独计量 10 秒等价 live renderer 输入的处理时间。macOS（M4 Pro）9.1.6／22.2 的渲染 RTF 分别约 0.030／0.057，Windows 9.1.6 约 0.066；均无 underrun，
RSS 在预热后未持续增长。此合成基准不替代物理设备或更高对象数素材的实测。
可复现命令为 `mr_adm_triple_balance_scene_benchmark [9.1.6|22.2] 60`，必须使用 Release（R3 G 起为 `mradm-ffi` 的 Rust example，null 输出同上为 10 ms 周期的 Rust 时钟线程）。
来源哈希、PCM 哈希和详细结果见 [验证记录](evidence/live-triple-balance/validation.json)。

### Scene PCM 视图修正验证（2026-10-24）

4.6 C 的共享 FFI 原先为每块 PCM 创建 `Vec`；计数回归在预热后的 16 次调用中测得 16 次分配。
改为借用输入记录后，Triple Balance 与 VBAP 的三种多声道布局均在相同检查及 reset 中保持零分配。
FFI 回归另覆盖空帧、静音 plane、空指针、未对齐／溢出长度、重叠缓冲区和失败后的状态恢复。

macOS arm64 的 72 项 Rust 测试、两个 C++ 定向回归、clippy、FFI 头校验和规模棘轮通过。
无诊断插桩 Release 对照主线 `3cd30e3f`：全部 88 个 Scene 重放的 704 个文件逐字节相同，
其中 352 份为 PCM；另通过 352 项同进程重复性检查和 26 项适用的固定／碎片分块检查。
候选复用主线未改动的原生库，以相同 Release 参数重编三个 Scene 适配源并链接修正后的 Rust 库。
未执行 Windows、诊断矩阵或性能计时。详见[逐例哈希与验证范围](evidence/scene-pcm-views/macos-comparison.json)。

## 模块边界

`MacinRender::ADMRenderTripleBalance` 通过私有适配层使用 Rust 数值内核：

- Rust 持有点源/尺寸/22.2 几何、编译事件表、运动/过渡状态、四路去相关和数值快照；
- C++ 保留对象与 bed 语义、effective report、覆盖发布、文件读写、窗口调度及快照 LRU；
- 与 VBAP 共享的 PCM 增益时间线已由 Rust 持有，C++ 继续复用读取、取消和异步计量编排。

生产目标不依赖 SAF 或 libear；详细所有权、错误边界和验收见
[Rust Triple Balance 迁移](RUST_TRIPLE_BALANCE_MIGRATION.md)。
历史测量 FIR 对照工具 `tests/support/triple_balance_size_filter.*` 已于 R3 B 删除（只有它自己的测试使用，从未用于生产渲染）。

## 名称与公开资料

`balance` 使用单个 `l`。专利 US9467791B2 的表 12（PDF 第 25 页，第 28 栏）
写作 `dualBallance: Dolby method`，同篇正文第 22 栏及权利要求 10、20 则写 `dual balance`。
这构成拼写不一致，没有证据说明双 `l` 是另一种算法。

ITU-R BS.2127-1 §7.3.10（印刷页 53）将 Cartesian point source panner 明确称为
5.1/7.1 dual-balance 概念的三维扩展：相邻 Z 层、Y 行、X 列逐级分配，声道增益为
三轴权重的乘积。Hanschke 等人的 2023 年论文引言直接使用
“dual/triple balance amplitude panning”。因此 Triple Balance 有公开算法家族的依据。
本项目的固定几何、量化、参考语义、尺寸滤波和 22.2 扩展仍以各自的实现与验证为准。

- [US9467791B2](https://patents.google.com/patent/US9467791B2/en)
- [ITU-R BS.2127-1](https://www.itu.int/dms_pubrec/itu-r/rec/bs/R-REC-BS.2127-1-202311-I!!PDF-E.pdf)
- [Improved Panning on Non-Equidistant Loudspeakers with Direct Sound Level Compensation](https://arxiv.org/html/2310.17004v2)
