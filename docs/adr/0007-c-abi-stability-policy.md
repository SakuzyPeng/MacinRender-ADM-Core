# ADR 0007：C ABI 稳定性承诺与版本策略

> 状态：已接受（已进入阶段 2，当前 ABI 为 stable v1.57）
> 日期：2026-05-17（增量记录持续更新至 2026-12-09 的 v1.57）
> 适用范围：`adm_c_api` 模块（`include/adm/c_api.h` 与 `src/adm_c_api/`），以及任何通过该 ABI 的下游绑定（GUI（图形用户界面）、Rust CLI、Python/Node/Swift 绑定）。`adm_core` 与 `adm_render*` 的 C++ 内部 API 不受本 ADR 约束。
> 2026-10-16：[ADR 0021](0021-rust-primary-project.md) 保留本 ADR 的全部兼容规则；实现语言不属于承诺，`adm_c_api.cpp`、`noexcept` 与 CMake `SOVERSION` 等实现条款在 C ABI 迁移期改写。

## 背景

`include/adm/c_api.h` 已经在 M1 阶段定义了最小 C ABI：

- 2 个 opaque struct（`adm_context_t`、`adm_render_result_t`）
- 1 个 enum（`adm_error_code_t`，6 个值）
- 1 个 callback typedef（`adm_progress_cb`）
- 6 个导出函数

这套接口在 M2/M3 实现阶段会持续演化——`adm_render_file` 大概率要补 RenderOptions 表达、result 句柄要补声道数/时长/响度等查询函数、可能新增 `adm_probe_file` 等。如果在演化期间放任改 signature、改 enum 值、改 struct 字段顺序，第一波接入的绑定方（特别是 Swift GUI）每次升级都要重写胶水代码，迁移成本不可控。

但另一方面，**M2/M3 完成前就锁死 ABI 是过早承诺**——领域模型尚未稳定，错误码可能漏掉关键场景，RenderOptions 字段尚未对齐 BS.2127 全集。

本 ADR 划清"实验期" 与"稳定期"的边界，定义稳定后的版本策略、兼容规则与 deprecation 流程，避免在 M2 中途因"是不是要走稳定流程"而反复纠结。

## 决策

C ABI 走 **两阶段稳定** 模型：

### 阶段 1：实验期（M1 ~ M3）

- 现行所有 C ABI 符号视为 **不稳定（experimental）**，下游不应假设跨 commit 二进制兼容。
- 在 `include/adm/c_api.h` 顶部加注释明确：

  ```c
  /*
   * STATUS: experimental.
   * 本 C ABI 在 M3 完成（首个端到端渲染闭环跑通）前不承诺二进制兼容。
   * 升级到任何 0.x.y 版本都可能要求重新编译绑定方。
   * 稳定承诺与版本策略：docs/adr/0007-c-abi-stability-policy.md
   */
  ```

- 项目版本号保持 `0.x.y`（CMake `project(... VERSION 0.x.y)`），不发布 SONAME。
- 允许任意修改 signature、enum 值、struct 字段、callback 形参。

### 阶段 2：稳定期（M3 完成后）

- M3 验收（`libear` 后端最小闭环跑通、至少一个 golden fixture 可端到端渲染）后正式宣布 ABI v1。
- 版本号切到 `1.0.0`，CMake 与共享库 SONAME 同步：

  ```cmake
  set_target_properties(mr_adm_c_api PROPERTIES
      VERSION ${PROJECT_VERSION}        # 例如 1.2.3
      SOVERSION ${PROJECT_VERSION_MAJOR})  # 例如 1
  ```

- 引入版本宏（在 `include/adm/c_api.h` 顶部）：

  ```c
  #define ADM_API_VERSION_MAJOR 1
  #define ADM_API_VERSION_MINOR 0
  #define ADM_API_VERSION_PATCH 0
  #define ADM_API_VERSION ((ADM_API_VERSION_MAJOR * 10000) + \
                           (ADM_API_VERSION_MINOR * 100)   + \
                            ADM_API_VERSION_PATCH)
  ```

  绑定方可用 `#if ADM_API_VERSION >= 10200` 做条件编译。
- 新增运行时查询函数：

  ```c
  int adm_api_version_major(void);
  int adm_api_version_minor(void);
  int adm_api_version_patch(void);
  ```

  允许动态加载（dlopen）场景验证版本。

## 稳定后的兼容规则（v1 之后）

### 允许（不破坏 ABI）

- 在 `adm_error_code_t` enum 末尾追加新值。
- 新增导出函数（保留旧函数）。
- 在 opaque struct 内增删字段（因为下游不能依赖布局）。
- 给函数新增 `noexcept` 保证（不影响调用方）。
- 文档与注释修改。

### 禁止（破坏 ABI）

- 修改现有函数 signature（参数、返回值、调用约定）。
- 修改 `adm_error_code_t` 中已有值（重排或删除）。
- 修改非 opaque struct 的字段顺序、类型或大小。
- 修改 callback `adm_progress_cb` 形参或调用约定。
- 修改宏 `ADM_API_VERSION_*` 的含义。
- 删除导出函数（必须走 deprecation 流程，见下）。

### v1.57（additive，8.1.4.4 静态扬声器床）

已有渲染选项和 Scene 配置接受布局 ID `8.1.4.4`。布局、输入预设、后端和交付格式可通过原能力查询发现。Windows 系统空间音频按 17 个静态对象提交。未新增函数或枚举，POD、既有布局顺序和 SOVERSION 不变。见 [8.1.4.4 声道顺序](../architecture/WINDOWS_STATIC_BED.md)。

### v1.56（additive，Windows 扬声器几何预设）

`adm_speaker_geometry_t` 新增 `WINDOWS_SPATIAL_OFF=2`、`WINDOWS_SONIC=3`、`DOLBY_ATMOS_HEADPHONES=4`、`DTS_HEADPHONE_X=5`（前缀均为 `ADM_SPEAKER_GEOMETRY_`）。渲染选项和 Scene 配置复用原字段。0 和 1 仍表示 standard 和 apple，无效编号仍返回 `INVALID_ARGUMENT`。未新增符号，函数签名、POD 布局与 SOVERSION 均未改变。测量范围及未覆盖声道见 [Windows 扬声器几何](../architecture/WINDOWS_SPEAKER_GEOMETRY.md)。

### v1.55（additive，Triple Balance 输出几何）

Triple Balance 接受既有几何预设和 v1.54 的实测 JSON。Standard 模式适用于离线渲染、文件流式渲染及 Scene 流式渲染。D 模式沿用已有离线范围。Scene 创建和后端切换复用原入口。调用方可用 API minor ≥ 55 检测支持。公开枚举、函数签名、结构大小和 SOVERSION 均未改变。详见 [Triple Balance 扬声器几何](../architecture/TRIPLE_BALANCE_RENDERER.md#扬声器几何)。

### v1.54（additive，自定义输出扬声器方向）

- `adm_render_options_set_speaker_geometry_json` 和 `adm_render_options_set_speaker_geometry_file` 在调用期间解析 UTF-8 文本或路径，选项持有解析结果。NULL 输入恢复标准几何，传入预设也会替换已有配置。失败保留上一次成功的选择，可选 `out_error` 由 `adm_free_string` 释放。
- 离线渲染和文件流式渲染均在解析出实际后端和输出布局后校验配置。布局不匹配返回 `INVALID_ARGUMENT`，后端不支持返回 `UNSUPPORTED`。
- Scene 流式渲染新增 `adm_create_scene_stream_with_speaker_geometry` 和 `adm_scene_stream_switch_backend_with_speaker_geometry`，支持 SAF VBAP。提供 JSON 时 `speaker_geometry` 填 `STANDARD`。NULL JSON 使用原预设。切换沿用 `switch_backend_ex` 的淡化及错误字符串所有权约定。设备端系统空间音频布局仍由平台定义。
- 既有枚举、结构大小、函数签名和 SOVERSION 保持不变。坐标与文件格式见 [CLI 指南](../guides/CLI_USAGE.md)。

### v1.53（additive，ROOM 逐声源早反射与晚场发送）

- `adm_room_config_t` 末尾追加借用的 UTF-8 指针 `source_levels_json`。64 位结构由 40 扩展到 48 字节。调用期间解析并保存增益，返回后调用方可释放文本。
- 32 字节调用方使用标定电平。40 字节调用方继续读取 v1.52 的 `late_level_db`。两个版本的逐源增益都取 1。NULL 或空数组同样表示所有源使用标定电平。
- 选项、创建流、检查和换房沿用现有入口，格式见[逐声源设置](../architecture/REALTIME_ROOM_RENDERING.md#逐声源早反射与晚场发送)。

### v1.52（additive，房间晚场电平）

- `adm_room_config_t` 在 v1.46 结构（64 位平台 32 字节、末尾无填充）之后追加 `double late_level_db`，
  新结构为 40 字节。只有 `struct_size` 覆盖该字段时才读取；旧调用方传 32 得到 0 dB，
  不读取调用方结构范围之外的字节。小于 32 仍拒绝。
- 取值 [−30, 6] dB，相对房间包的 `late_energy`；非有限数及越界值返回 `INVALID_ARGUMENT`。
  0 dB 与修正前逐位相同，门禁矩阵不变。只缩放晚场，直达、早反射与空间房间的早期散射不变。
- 渲染选项、Scene 创建、Monitor／Scene 换房和检查都接受该字段。同一房间包换修正值按换房
  交叉淡化；检查 JSON 追加 `late_level_db`，`room_hash` 仍为清单身份。
- 函数签名与符号不变，`SOVERSION` 保持 1。语义与测量见
  [实时房间渲染](../architecture/REALTIME_ROOM_RENDERING.md#晚场电平)。

### v1.51（additive，房间实时轻量档位）

- `adm_room_quality_t` 末尾追加 `ADM_ROOM_QUALITY_LIGHT=2`（内部处理策略 `room-light-v1`）；
  既有 `EXACT=0`、`REALTIME=1` 数值与语义不变。
- 复用既有 `adm_render_options_set_room_quality`、`adm_room_inspect_with_quality` 与
  `adm_create_scene_stream_with_room_quality` 选档；未新增导出符号或修改公开 POD 布局，
  `SOVERSION` 保持 1。
- 房间检查 JSON 追加 `late_field_inputs`、`late_taps`、`effective_hrir_output_taps` 和
  `effective_band_taps` 加法字段；能力 JSON 在 `room-binaural` 的 `qualities` 中追加 `light`。
- 算法取舍、数值与使用边界见 [ADR 0020](0020-room-quality-tiers.md)。

### v1.50（additive，左右独立 HpTF）

- 新增 `adm_hptf_stereo_config_t`、`adm_hptf_stereo_parameters_t`、`adm_hptf_stereo_info_t`，
  Monitor 与 Scene 输出的双耳文件/内存 setter、双耳状态 getter，以及 Scene 文件 `_ex` setter。
- 左右 PEQ、前级及历史独立；两耳共享安全衰减目标、发布快照、淡化时钟和 revision。
  空配置耳仍接受共同衰减。任一耳失败不发布任何一耳；参数由核心复制持有。
- 旧 setter 保留双耳共用及数值行为；旧 getter 在生效配置非对称时返回 `UNSUPPORTED`，
  不写输出。新 getter 同次返回左右 `adm_hptf_info_t`，只需初始化外层 `struct_size`。
- 既有公开结构大小、布局、符号和签名不变，`SOVERSION` 保持 1；既有 `hptf` 能力标记不变。
  具体旁路、热更新、线程及错误约定见 [HpTF](../architecture/hptf-eq.md#independent-ears-c-abi-v150)。

### v1.49（additive，房间自动坐标映射）

- `adm_room_config_t.metres_per_unit=0` 新增为以听者为原点、按房间各轴可用长度自动映射。
  正数 `[0.01, 100]` 保留固定比例及原数值路径；负数、非有限数和其余值仍拒绝。
- 公开结构大小、字段布局、函数签名及符号不变。既有显式传入 1.5 的调用保持原行为。
- 三种渲染流程共用 Rust 几何层；换房保留映射模式，head-locked 内容使用会话初始房间尺度。
- CLI 省略比例时默认自动映射；诊断 JSON 的 `coordinate_mapping` 描述生效模式与物理几何。
  具体语义和验证见 [ROOM 自动映射](../architecture/ROOM_COORDINATE_MAPPING.md)。

### v1.48（additive，房间精确／实时档位）

- 新增 `adm_room_quality_t`（`EXACT=0`、`REALTIME=1`）、
  `adm_render_options_set_room_quality`、`adm_room_inspect_with_quality` 和
  `adm_create_scene_stream_with_room_quality`。旧入口仍默认精确档位。
- 档位在会话创建时固定；房间切换和 epoch reset 保留档位。无效枚举返回
  `INVALID_ARGUMENT`；非房间 Scene 后端不接受实时房间档位。
- 仅扩展 opaque options 内部状态；`adm_room_config_t` 仍为 32 字节（64 位平台），
  所有既有函数和公开 POD 布局不变。检查与状态 JSON 增加档位和反射更新周期。
- 数值契约与使用方式见 [ADR 0020](0020-room-quality-tiers.md)。

### v1.47（additive，房间屏幕映射）

- 新增 `adm_render_options_set_screen_config_json` 与 `adm_create_scene_stream_with_room_ex`。
  屏幕配置使用 `mradm.screen-config` v1 JSON，复制后由 options／会话持有；NULL 表示未配置。
- 所有既有函数与公开 POD 布局保持不变，包括 Scene 嵌套结构和 `adm_room_config_t`。
  制作／重放屏幕在会话创建时固定，换房及 epoch reset 保留配置；改变屏幕须创建新会话。
- 当前仅房间后端应用配置。无重放屏幕时保持原输出；文件从 Programme 投影制作屏幕几何，
  多 Programme 制作屏幕定义冲突时要求显式 reference 覆盖。原 XML 往返不受影响。

### v1.46（additive，房间模块）

- 追加 `ADM_RENDERER_ROOM_BINAURAL=8`；新增 opaque `adm_room_t`、加载／检查、
  RenderOptions 房间配置及 `adm_create_scene_stream_with_room`。原 Scene 嵌套结构布局不变。
- `adm_room_config_t`（64 位平台为 32 字节）以 `struct_size` 开头，配置复制并持有资源；
  创建会话后调用方可销毁资源句柄。活动资源完全在内存中。
- Monitor／Scene 房间切换异步准备，错误保留当前房间；公开状态与实际坐标使用版本化 JSON，
  字符串通过 `adm_free_string` 释放。头姿继续从既有 worker 接口应用。
- 房间后端 Scene 坐标接受有限实数，再由房间射线边界约束；其它后端仍使用原 `[-1,1]` 校验。
- 完整节目追加有限尾声；显式窗口长度保持精确。实现状态与验收证据见
  [原生实时房间渲染](../architecture/REALTIME_ROOM_RENDERING.md)。

如需任一禁止变更，必须发布 `2.0.0`（主版本升级），SONAME 同步切到 `.so.2`，旧版本可在过渡期共存。

### Deprecation 流程

- 标记为 deprecated 的函数在 header 中加注释 + `__attribute__((deprecated))`（GCC/Clang）或 `__declspec(deprecated)`（MSVC）：

  ```c
  ADM_API_DEPRECATED("使用 adm_render_file_v2() 替代")
  adm_error_code_t adm_render_file(...);
  ```

- Deprecated 函数 **至少保留 2 个 minor 版本**（例如在 1.3 标记 deprecated，最早在 1.5 才可删除），给绑定方迁移窗口。
- Major 版本升级（2.0）可一次性删除所有已 deprecated 函数。

## 变更记录（实际发布的 ABI 演化）

### v1.45（additive，向后二进制兼容）

- 新增 `adm_triple_balance_mode_t`（`STANDARD=0`、`D=1`）与
  `adm_render_options_set_triple_balance_mode`。默认标准模式；D mode 限 Triple Balance 的
  48 kHz／9.1.6 与实验性 22.2 离线渲染。无效枚举返回 `INVALID_ARGUMENT`，不支持的组合在渲染准备时拒绝。
- 能力 JSON 增加可选 `modes` 描述，供调用方查询各模式的布局、采样率与实时支持范围。
- 仅扩展 opaque options 内部字段和新增符号；既有 enum、非 opaque POD、函数及回调布局不变。

记录已发布的 ABI 表面变化，便于绑定方查阅。所有变更均遵循上述兼容规则。

### v1.0.0（首个稳定版本）

阶段 2 切换时冻结的最小表面：

- opaque：`adm_context_t`、`adm_render_result_t`
- enum：`adm_error_code_t`（`ADM_ERROR_OK`..`ADM_ERROR_INTERNAL`，0..6）
- callback：`adm_progress_cb`
- 函数：版本查询 ×3、`adm_create_context` / `adm_destroy_context`、`adm_render_file`、
  `adm_destroy_render_result`、`adm_render_result_error_code` / `adm_render_result_message`

### v1.1.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

全部为新增符号 / opaque 内部扩展，**未触碰任何 v1.0 已有 signature、enum 值或 callback**，
因此是 minor 升级。`include/adm/c_api.h` 顶部新增 `#include <stdint.h>`（C 标准头，符合写法约束）。

- **新 enum**（值从 0 起，镜像对应 C++ 枚举，末尾可继续追加）：
  `adm_renderer_t`、`adm_output_bit_depth_t`、`adm_speaker_spread_mode_t`、
  `adm_binaural_spread_mode_t`、`adm_iamf_container_t`、`adm_log_level_t`。
  每个加 `static_assert(sizeof == sizeof(int))`，并在 `adm_c_api.cpp` 加 enum 值 ↔ C++ 枚举的
  交叉 `static_assert`。
- **新 opaque**：`adm_render_options_t`（options builder 句柄）、`adm_scene_info_t`（probe 摘要句柄）。
- **Options builder**：`adm_create_render_options` / `adm_destroy_render_options` + 一组 setter，
  覆盖 CLI 全部用户选项（renderer、output_layout、bit_depth、loudness/peak、bitrate、interp、
  smoothing、spread mode、iamf container、sofa/semantic 路径）。校验失败的 setter 返回
  `adm_error_code_t`（非法 enum / NaN-inf / 越界 → `ADM_ERROR_INVALID_ARGUMENT`，OOM →
  `ADM_ERROR_INTERNAL`），范围与 CLI（`src/adm_cli/render_command.cpp`）保持一致；不会失败的
  POD setter 仍返回 `void`。
- **Render**：`adm_render_file_ex`（带 options；`opts==NULL` 等价全默认）。旧 `adm_render_file`
  转调 `_ex` 传 NULL，行为完全不变。
- **Result 访问器**：`adm_render_result_output_path`、`adm_render_result_loudness_lufs` /
  `adm_render_result_peak_dbtp`（返回 1/0 表达 optional），以及诊断日志
  `adm_render_result_log_count` / `adm_render_result_log_entry`（渲染期捕获的
  warning/info/debug 行，字符串归 result 句柄所有）。
- **Probe**：`adm_probe_file` / `adm_destroy_scene_info` + 6 个标量访问器（sample_rate、
  channels、frames、duration、programme/object count），经 `RenderService::probe` 实现，
  不让 ABI 直接依赖 `ADMIo`（守 ADR 0003）。
- **Scene inspect（JSON）**：`adm_inspect_file_json` 解析整树并返回 JSON 字符串（schema 1:1
  镜像 `mradm inspect`：file / programmes / contents / objects（逐 track / 逐 block）/
  hoa_tracks / import_warnings），`adm_free_string` 释放。经 `RenderService::inspect_json`
  实现（守 ADR 0003）；序列化用 nlohmann/json，但**全程 TU-local PRIVATE**，对外只返回
  `std::string`，无第三方类型跨边界（守 ADR 0003 / 0004）。该函数引入下述新所有权惯例。
  JSON root 带稳定标识 `"schema": "mradm.scene-inspect"` / `"schema_version": 1`。
  另有 `adm_inspect_file_xml`（镜像 `mradm inspect --xml`）返回 BWF 内嵌的原始 `<axml>`
  ADM XML 块（verbatim），经 `RenderService::axml`（转调 `io::get_axml`）实现，同样用
  `adm_free_string` 释放、`out_xml==NULL` 仅校验。
- **Policy template（JSON）**：`adm_policy_template_json`（镜像 `mradm inspect
  --write-semantic-policy-template`）返回某场景的可编辑中性 semantic-policy 模板 JSON
  （root 带 `"schema": "mradm.semantic-policy.v1"`，是合法 policy 文档），GUI 可在内存编辑后
  再经 `adm_render_options_set_semantic_policy_path` 回灌。经 `RenderService::policy_template_json`
  实现（转调 `build_semantic_policy_template`），同样 `adm_free_string` 释放、`out_json==NULL` 仅校验。
- **Capabilities（JSON）**：`adm_capabilities_json` 枚举可用 renderer 后端及其能力，返回 JSON
  字符串（schema 1:1 镜像 `mradm backends`：每个后端的 feature flags + supported layouts，
  并带 `"renderer"` 字段对应 `adm_render_options_set_renderer` 的取值），`adm_free_string`
  释放。经 `RenderService::capabilities_json` 实现（守 ADR 0003），同样 nlohmann TU-local
  PRIVATE、对外只 `std::string`。JSON root 带 `"schema": "mradm.capabilities"` /
  `"schema_version": 1`。
- **Layouts（JSON）**：`adm_layouts_json` 返回输出声道顺序参考表（schema 1:1 镜像
  `mradm layouts`：每个 format+layout 的 channels / container / order / note，外加派生的
  `supported_by`——哪些 renderer 支持该布局），`adm_free_string` 释放。经
  `RenderService::layouts_json` / `output_layouts` 实现；声道顺序表搬到引擎
  （`src/adm_engine/layout_table.cpp`）做**单一数据源**，CLI `mradm layouts` 与 C ABI 共用，
  消除原 CLI 本地表的漂移风险。nlohmann TU-local PRIVATE、对外只 `std::string`。
  JSON root 带 `"schema": "mradm.layouts"` / `"schema_version": 1`。

### v1.2.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

只新增两个 options setter，**未触碰任何已有 signature、enum 值或 callback**，因此是 minor 升级。

- **输出区间裁剪 setter**：`adm_render_options_set_render_start_sec` /
  `adm_render_options_set_render_end_sec`，在渲染时间线（等于输入时间线）上裁出 `[start, end)` 段。
  `start` 需有限且 `>= 0`；`end` 取 `sec <= 0` 表示"清空 / 渲染到结尾"（对应 C++ 侧 `optional` 的
  `nullopt`），正值才设置，非有限 → `ADM_ERROR_INVALID_ARGUMENT`。`end > start` 的关系在渲染时校验
  （与 CLI `--start` / `--end` 同一引擎路径）。`opts==NULL` 按既有惯例返回 `ADM_ERROR_OK`（no-op）。
- **响度/真峰口径**：后端对裁剪窗口内联计量，故裁剪后文件的 `adm_render_result_loudness_lufs` /
  `adm_render_result_peak_dbtp` 与写入的元数据均描述被保留段（不是完整渲染）；无额外文件遍历，
  无裁剪时与既有行为 bit-exact。
- 字段经 `adm_render_file_ex` 直接透传到 `RenderService`，**未新增 render 入口**。

### v1.3.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

只新增一个 options setter，**未触碰任何已有 signature、enum 值或 callback**，因此是 minor 升级。

- **最终增益 setter**：`adm_render_options_set_final_gain_db`，设置一个**不受限制**的最终增益（dB），
  在所有自动增益 staging（loudness 归一 / peak makeup / peak limit）**之后**无条件施加。它**故意绕过
  peak limit**——在 peak clamp 计算完成后才叠加，因此可把信号推过峰值上限与 0 dBFS（integer 输出可能
  削顶，由调用方负责）。`0` 为 no-op。**不设范围上限**（符合"不受限制"语义），但非有限值（NaN/inf）→
  `ADM_ERROR_INVALID_ARGUMENT`。`opts==NULL` 按既有惯例返回 `ADM_ERROR_OK`（no-op）。
- **口径**：增益被并入引擎的合并增益一次施加，故裁剪/响度处理后的 `adm_render_result_loudness_lufs` /
  `adm_render_result_peak_dbtp` 与写入的元数据均**反映含 final gain 后**的实际文件电平。
- 字段经 `adm_render_file_ex` 直接透传到 `RenderService`，**未新增 render 入口**。

### v1.4.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

新增一个 opaque 类型、四个生命周期函数与一个 options setter，**未触碰任何已有 signature、enum 值或
callback**（已冻结的 `adm_progress_cb` 维持原样、未改返回值），因此是 minor 升级。面向 GUI 的「取消」按钮：
此前 `ADM_ERROR_CANCELLED` 已在 enum 中定义但引擎无任何代码路径可产生它，本次将其打通为可达。

- **取消句柄**：新增 opaque `adm_cancel_token_t`（内部包 `std::stop_source`）与
  `adm_create_cancel_token` / `adm_destroy_cancel_token`（严格配对）/ `adm_cancel`（请求取消，幂等）/
  `adm_reset_cancel_token`（换入新 `stop_source` 以复用 token）。所有函数对 `NULL` 均为安全 no-op。
- **关联到渲染**：`adm_render_options_set_cancel_token` 把 token 以**借用指针**（非持有）挂到 options 上；
  token 必须存活至引用它的渲染返回。`token==NULL` 清除关联（渲染变为不可取消），`opts==NULL` 为 no-op。
  C 侧 options 仅保存指针，在 `adm_render_file_ex` 内才 `get_token()` 解析出 `std::stop_token`，
  确保 `adm_reset_cancel_token` 换源后总能被下一次渲染观察到。
- **线程语义**：与 `adm_context_t`「单线程 / 外部串行化」不同，`adm_cancel` **显式允许跨线程**——可与正在
  另一线程执行、引用同一 token 的 `adm_render_file_ex` 并发调用（依托 `std::stop_source`/`std::stop_token`
  的并发契约）。`adm_create` / `adm_reset` / `adm_destroy` **不**线程安全，须在渲染返回后才调用。
- **引擎行为**：`RenderOptions` / `RenderPlan` 各增 `std::stop_token cancel_token`（std 类型，未违反
  ADR 0003 的第三方边界）。`RenderService` 在导入后插入粗粒度检查点，各 renderer（EAR / VBAP / HOA /
  binaural）在帧循环边界检查 `stop_requested()`，命中即返回 `ErrorCode::cancelled` → `ADM_ERROR_CANCELLED`。
  取消（或任何中途失败）时，direct WAV/CAF 的部分写出文件会被删除（lossy 输出由既有 `TempFileGuard` 兜底），
  故取消不留截断残件。
- **未新增 render 入口**：token 经既有 `adm_render_file_ex`/options 透传，`adm_render_file` 与
  `adm_render_file_ex(opts==NULL)` 行为不变（不可取消）。

### v1.5.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

新增两个 options setter、一个 result accessor，**未触碰任何已有 signature、enum 值或 callback**，因此是
minor 升级。此前语义策略接口不对称——模板可经 `adm_policy_template_json` 取到内存字符串，但应用只能经
`adm_render_options_set_semantic_policy_path`（文件路径）、report 也只能经 `set_semantic_report_path`
写文件。本次把读写两端都补成内存接口，GUI 可全程不落临时文件。

- **内存策略输入**：`adm_render_options_set_semantic_policy_json` 接受 UTF-8 JSON 字符串
  （schema `mradm.semantic-policy.v1`），内部拷贝；`NULL`/`""` 清空。**优先级高于
  `semantic_policy_path`**（两者并存时记一条 warning 并采用内存策略）。畸形 JSON 不在 setter 处诊断，
  而是在渲染时作为错误浮现（与文件路径一致）。`opts==NULL` 返回 `ADM_ERROR_OK`，OOM 返回
  `ADM_ERROR_INTERNAL`。
- **内存报告捕获**：`adm_render_options_set_capture_semantic_report(opts, enabled)` 开启后，渲染会把
  生效语义报告（schema `mradm.semantic-report.v1`）一并捕获到内存，经
  `adm_render_result_semantic_report_json` 读取。与 `semantic_report_path`（写文件副本）相互独立，可同时使用。
- **报告 accessor 生命周期**：返回的字符串由 result 句柄持有，存活至 `adm_destroy_render_result`，
  **不可** 交给 `adm_free_string`（区别于 `adm_inspect_file_json` 等"调用方拥有"的接口）。未捕获或
  `result==NULL` 时返回 `NULL`。无论渲染错误码为何都可读取，便于在后段失败时仍展示报告。
- **引擎实现**：`semantic_policy.cpp` 把解析与报告生成各拆出纯内存函数
  （`parse_semantic_policy(string_view,label)` / `build_semantic_report(...)->string`），文件版
  （`load_semantic_policy_file` / `write_semantic_report_file`）转调之，文件输出字节不变；`RenderOptions`
  增 `semantic_policy_json` / `capture_semantic_report`，`RenderResult` 增 `semantic_report_json`。
  字段经既有 `adm_render_file_ex` 透传，**未新增 render 入口**。

### v1.6.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

新增一个只读 JSON 查询，**未触碰任何已有 signature、enum 值或 callback**，因此是 minor 升级。补齐
GUI 缺失的"输出容器可用性 / 约束"可编程查询——此前这套矩阵（FLAC ≤8ch、Opus 固定 48k、APAC macOS-only、
IAMF 需 `MR_ADM_ENABLE_IAMF=ON`、bitrate 区间）只在 README 文档里，GUI 只能硬编码、跨平台/不同构建易错。

- **输出格式查询**：`adm_output_formats_json(context, out_json)` 返回 JSON（root 带
  `"schema": "mradm.output-formats"` / `"schema_version": 1`），结构同 `adm_layouts_json`：`out_json`
  须非 NULL，结果为**调用方拥有**的堆字符串，经 `adm_free_string` 释放。不做项目文件 I/O；但在 IAMF 开启的
  构建中，计算 `iamf_mp4_packager` 标志会探测 PATH 并可能短暂 fork `mp4box`/`ffmpeg -version`（默认
  `MR_ADM_ENABLE_IAMF=OFF` 构建该标志为 false、不探测）。调用方若在热路径上使用应缓存结果。
- **内容**：`formats` 数组每项含 `format` / `extensions` / `available`（+ 不可用时的
  `available_reason`）/ `lossy` / `max_channels`（0=无限）/ `fixed_sample_rate`（0=任意）/
  `supports_height`，以及可选 `bit_depths`、`bitrate_kbps_per_ch`（Opus）或 `bitrate_kbps_total`
  （APAC）。root 另带 `features` 对象：`apac` / `iamf` / `iamf_mp4_packager` / `sofa` 构建/平台开关。
- **引擎实现**：新增静态格式表 `src/adm_engine/format_table.cpp`（与 `layout_table.cpp` 并列，nlohmann
  TU-local PRIVATE、对外只 `std::string`），可用性来自 `audio::apac_encoding_available()`（新增，
  `__APPLE__` 守卫）、`audio::iamf_encoding_available()` / `audio::iamf_mp4_packager_available()`（已有）、
  `binaural_sofa_supported()`（新增，`SAF_ENABLE_SOFA_READER_MODULE` 守卫）。经
  `RenderService::output_formats_json()` 暴露。**未新增 render 入口、未触碰渲染路径**。

### v1.7.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

新增一个 enum 与一个纯映射函数，**未触碰任何已有 signature、enum 值或 callback**——特别地，已冻结的
`adm_progress_cb`（`stage` 仍为 `const char*`）签名不变。补齐 GUI 做分阶段进度 / 本地化所需的阶段枚举。

- **进度阶段枚举**：`adm_render_stage_t`（`ADM_STAGE_UNKNOWN=0` 起，至 `ADM_STAGE_FINISHED`）镜像
  `mradm::RenderStage` 的语义集合；`ADM_STAGE_UNKNOWN` 用于 NULL/无法识别的字符串。
- **映射函数**：`adm_render_stage_from_string(const char* stage)` 把回调里的 `stage` 字符串映射为枚举，
  纯函数、线程安全、不分配，可直接在进度回调里调用。`stage` 字符串本就是回调契约的稳定部分；GUI 无需自行
  字符串匹配。
- **防漂移**：`stage_name()`（enum→string）与 `adm_render_stage_from_string()`（string→enum）共享同一组
  字符串；进度回调测试端到端渲染并断言引擎实际发出的每个 stage 都不映射为 `ADM_STAGE_UNKNOWN`，守住两者一致。
- **零回调改造**：未引入新回调类型、未新增 render 入口；既有调用方完全不受影响。

### v1.8.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

新增一个 opaque 类型与三个函数,**未触碰任何已有 signature、enum 值或 callback**。面向 GUI 时间线拖动
(scrubbing):此前每次渲染一个窗口都要重新 import ADM + 应用语义策略,反复预览同一文件代价高。

- **预览会话**:opaque `adm_preview_session_t` + `adm_create_preview_session(ctx, input, opts, out)` /
  `adm_preview_render_window(session, start_sec, end_sec, out_path, cb, ud, result)` /
  `adm_destroy_preview_session`(create/destroy 严格配对)。create 时 import + 应用策略**一次**,缓存
  处理后的 `AdmScene`;render_window 复用缓存 scene(跳过 import + 策略)+ Phase 1 的按需窗口渲染。
- **窗口参数**:`start_sec` 须有限且 `>= 0`;`end_sec <= 0` 表示"到结尾"(与 `set_render_end_sec` 一致),
  正值在渲染时校验 `> start`。`opts` 的 trim 字段被忽略——窗口由每次调用提供。`opts` 可为 NULL。
- **生命周期/线程**:session 非线程安全(同 context,单线程或外部串行化);`opts` 引用的 cancel token 在
  create 时捕获,作用于该 session 的每次窗口渲染。result 句柄语义同 `adm_render_file_ex`。
- **引擎实现**:`RenderService::render` 增可选 `const AdmScene* preimported_scene` 参数(非 NULL 时直接
  用、跳过 import / 策略 / 报告);新增 `RenderService::prepare_preview_scene` 与 `PreviewSession`
  (`include/adm/render.h`)。语义策略 json/path 解析抽成 `resolve_and_apply_policy` 单一来源。
  **未新增 render 文件入口、未触碰渲染算法**。Phase 2a:仅缓存 scene;后端 prepare/render 拆分(矩阵/HRTF
  缓存)留待 Phase 2b。

### v1.9.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 APAC-in-CAF 输出追加容器选择，不改变既有 `.caf` 默认 PCM 行为。

- **新增 enum**：`adm_apac_container_t`，现有值为 `ADM_APAC_CONTAINER_MPEG4` 与 `ADM_APAC_CONTAINER_CAF`。
- **新增 setter**：`adm_render_options_set_apac_container(opts, container)`；`MPEG4` 为默认，`CAF` 要求最终输出路径为
  `.caf`，否则渲染时返回 invalid argument。
- **兼容性**：未修改 `adm_render_file_ex`、result、callback 或已有 option setter；旧调用方输出 `.caf` 仍得到
  float32 PCM CAF，只有显式设置 APAC CAF 容器时才写有损 APAC-in-CAF。

### v1.10.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 GUI 细粒度进度条追加结构化 progress v2；旧 `adm_progress_cb` 与既有 render/preview 入口保持不变。

- **新增 enum**：`adm_progress_operation_t`，描述阶段内具体操作（validate/probe/import/policy/plan/prepare/render/trim/gain/bit-depth/FLAC/Opus/APAC/IAMF/package/metadata/finish）。
- **新增结构体 callback**：`adm_progress_event_v2_t` + `adm_progress_v2_cb`。事件携带 `struct_size`、`adm_render_stage_t`、operation、整体进度、阶段进度、帧级 `current_frame/total_frames` 和临时 message 指针。
- **新增入口**：`adm_render_file_ex2` 与 `adm_preview_render_window_v2`，参数与既有 `_ex` / preview render 对齐，只把 progress callback 换成 v2。旧入口继续从同一内部事件降级为 `fraction/stage/message`。
- **进度口径**：整体进度按稳定阶段范围映射（前处理约 0.00–0.30、渲染 0.30–0.90、后处理/编码 0.90–0.99、完成 1.00），不承诺等价于耗时占比；GUI 可用帧字段和时间戳自行估算 ETA。

### v1.11.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 SAF HRTF 双耳后端补清晰 renderer 名称。

- **新增 enum 值**：`ADM_RENDERER_SAF_BINAURAL`，映射 C++ `RendererSelection::saf_binaural`。
- **Capabilities / layouts JSON**：追加 `"renderer": "saf-binaural"` 与 `supported_by: "saf-binaural"`。

### v1.12.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 GUI 输出选项补“实际支持矩阵”，避免调用方手动拼接 backends/layouts/formats 三张表。

- **新增入口**：`adm_render_support_matrix_json(context, out_json)`，返回调用方拥有的 UTF-8 JSON 字符串，仍用 `adm_free_string` 释放。
- **内容**：root schema 为 `"mradm.render-support-matrix"` / `schema_version: 1`，包含 `features`、`backends`、`layouts`、`targets`、`entries`。每个 entry 给出 `renderer` / `layout` / `target` / `format` / `container` / `encoding` / `supported`，不支持时带 `reason`。
- **目标拆分**：区分 PCM `caf` 与 `apac_caf`、`apac_mpeg4` 与 APAC CAF、raw `iamf` 与 `iamf_mp4`；APAC CAF / IAMF MP4 在 target 中声明需要的 option。
- **口径**：这是基于当前构建、平台、renderer capability、layout 表、format/container 约束的静态支持矩阵，不读取具体 ADM 文件；输入采样率等项目级条件仍由 render/probe 流程最终校验。

### v1.13.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 GUI/外部工具补通用 export 入口。

- **新增入口**：`adm_export_file`，复用现有导出路径，保持 render/preview ABI 不变。

### v1.14.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 IAMF scalable channel layers 增加显式 opt-in 配置；默认仍保持单层 IAMF 输出。

- **新增 setter**：`adm_render_options_set_iamf_layers(opts, iamf_layers_csv)`，CSV 例：`5.1,5.1.2,5.1.4,7.1.4`；`NULL` 或空字符串清除配置。
- **约束**：仅对 IAMF raw / IAMF MP4 输出生效；最后一层必须匹配最终输出布局，层级需单调增加，当前开放 `5.1`、`5.1.2`、`5.1.4`、`7.1`、`7.1.4`。
- **兼容性**：旧调用方不设置该字段时行为不变；高度输出中包含平面层只记录 warning，不阻断用户显式请求。

### v1.29.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为语义编辑器的实时静音补齐明确状态，与离线 semantic policy 的 `gain.mute` 保持一致。

- **实时静音**：`adm_monitor_override_t` 尾部追加 `mute`；非 0 时将匹配的 AudioObject 或
  DirectSpeakers `speaker_label` 声道设为静音，`gain_db` 在静音状态下忽略。
- **旧结构保护**：64 位 ABI 中，v1.23–v1.28 结构在 `head_locked` 后带 4 字节尾部对齐填充。
  v1.29 先追加 `reserved_v1_29` 占据该填充，再把 `mute` 放到旧 `sizeof` 之后；旧调用方的
  `struct_size` 因而不会覆盖 `mute`。解析端对缺失字段使用 `mute=0`。
- **后端语义**：EAR、SAF VBAP、HOA 与 SAF binaural 使用零增益；Apple AUSpatialMixer 将零线性增益
  映射到其输入增益下限 −120 dB。字段仍按现有 worker block 边界生效，并跨后端热切换保留。

### v1.30.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为内置 22.2（`9+10+3`）输出增加显式双 LFE 路由策略。

- **新增 enum**：`adm_lfe_routing_mode_t`，冻结值为 `ADM_LFE_ROUTING_DIRECT=0`、
  `ADM_LFE_ROUTING_SPLIT_POWER=1`。
- **新增 setter**：`adm_render_options_set_lfe_routing_mode()`；未知枚举返回
  `ADM_ERROR_INVALID_ARGUMENT`，`opts=NULL` 保持安全 no-op 并返回 `ADM_ERROR_OK`。
- **兼容性**：默认 `direct`，旧调用方行为不变；只追加 symbol 与 enum，不改变 opaque struct、现有
  signature 或枚举值，动态库 `SOVERSION` 继续为 1。
- **行为边界**：`split-power` 只适用于单一语义 LFE 的 22.2 输出；原生 LFE1+LFE2 素材在后端
  prepare 阶段返回 `ADM_ERROR_INVALID_ARGUMENT`。其它布局保持既有路由并记录 warning。

### v1.31.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 EAR / SAF 软件扬声器渲染增加可选择的 CoreAudio 固定输出几何；默认仍保持既有几何。

- **新增 enum**：`adm_speaker_geometry_t`，冻结值为
  `ADM_SPEAKER_GEOMETRY_STANDARD=0`、`ADM_SPEAKER_GEOMETRY_APPLE=1`。
- **新增 setter**：`adm_render_options_set_speaker_geometry()`；未知枚举返回
  `ADM_ERROR_INVALID_ARGUMENT`，`opts=NULL` 保持安全 no-op 并返回 `ADM_ERROR_OK`。
- **兼容性**：默认 `standard`，旧调用方输出不变；仅追加 symbol 与 enum，不改变 opaque struct、
  现有 signature 或枚举值，动态库 `SOVERSION` 继续为 1。
- **行为边界**：`apple` 只选择有效输出扬声器坐标，不修改输入 ADM 标称语义或声道顺序；
  Apple AUSpatialMixer 后端本身始终使用 CoreAudio 几何。LFE 不参与几何切换。

### v1.32.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 SAF / Apple 的 DirectSpeakers 增加显式标签直达与位置空间化双路由。

- **新增 enum**：`adm_direct_speakers_routing_mode_t`，冻结值为
  `ADM_DIRECT_SPEAKERS_ROUTING_AUTOMATIC=0`、`ADM_DIRECT_SPEAKERS_ROUTING_LABEL=1`、
  `ADM_DIRECT_SPEAKERS_ROUTING_POSITION=2`。
- **新增 setter**：`adm_render_options_set_direct_speakers_routing_mode()`；未知枚举返回
  `ADM_ERROR_INVALID_ARGUMENT`，`opts=NULL` 保持安全 no-op 并返回 `ADM_ERROR_OK`。
- **自动策略**：SAF 扬声器与 Apple 扬声器解析为 `label`；Apple binaural 解析为 `position`；EAR、
  SAF binaural、HOA 等后端在 `automatic` 下保持原生行为，显式 `label` / `position` 返回
  `ADM_ERROR_UNSUPPORTED`。Apple binaural 显式 `label` 同样返回 unsupported。
- **语义**：`label` 先精确匹配输出标签，再使用共享别名；未命中时做零扩散、无插值空间化，
  已知 BS.2051 / 别名标签优先使用标签方向，否则使用 ADM 标称位置，并 warning。`position`
  忽略非 LFE 标签，以零扩散、无插值位置空间化。需要位置回退但缺少位置时统一使用
  `(0°, 0°)` 并 warning。LFE 识别和既有专用路由始终优先。
- **兼容性说明**：ABI 仍为纯追加，旧二进制无需重编译，`SOVERSION` 继续为 1；但这是一次已明确
  接受的默认渲染语义调整——Apple 扬声器 DirectSpeakers 从旧 AmbienceBed 位置空间化改为标签直达。
  Apple binaural 默认仍保持位置空间化，SAF 默认保持标签路由。

### v1.33.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为实时覆盖补齐 ADM `headLocked` 的“继承 / 显式 false / 显式 true”三态，避免仅调增益的覆盖条目
意外把源 ADM 状态改成 scene-relative。

- **结构尾部扩展**：`adm_monitor_override_t` 在 v1.29–v1.32 结构的 64 位尾部填充位置先追加
  `reserved_v1_33`（调用方必须置 0），再追加 `head_locked_valid`。字段顺序、类型与旧字段均未改变；
  完整 v1.33 结构的 `struct_size` 才覆盖 valid 字段。
- **新调用方语义**：`head_locked_valid == 0` 表示不提供实时 head-lock 值，继承当前活动 ADM block 的
  有效 `headLocked`；非 0 才采用既有 `head_locked`（0=scene/world-relative，非 0=head-relative）。
- **旧调用方兼容**：v1.23、v1.29、v1.32 等旧 `struct_size` 均不含 valid 字段，解析端继续把旧
  `head_locked` 当作始终显式的值，保持 v1.23–v1.32 行为。数组仍以首元素 `struct_size` 为 stride，
  不读取调用方结构范围之外的字节。
- **托管绑定**：C# `AdmMonitorOverride` 同步追加两个尾字段；GUI 只有在用户实际改动 head-lock 时才置
  `HeadLockedValid=1`，仅 gain/mute/topology 编辑保持 0。
- **既有 JSON 接口的加法字段**：scene inspect schema v1 在对象及 Objects/DirectSpeakers/HOA block
  中追加有效 `head_locked`；schema 版本不变，旧消费者可忽略未知字段。

### v1.34.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

为 DirectSpeakers 增加用户定义的稀疏标签路由矩阵；GUI 控件不属于本版本，调用方先通过 C++、C ABI
或 CLI 提供配置。

- **冻结 enum 追加值**：`ADM_DIRECT_SPEAKERS_ROUTING_MATRIX=3`。既有
  `AUTOMATIC=0`、`LABEL=1`、`POSITION=2` 的数值和语义不变。
- **新增 setter**：`adm_render_options_set_direct_speakers_matrix_path()` 与
  `adm_render_options_set_direct_speakers_matrix_json()`。字符串在调用期间复制进 options；`NULL` 或空串
  清除对应配置；`opts=NULL` 保持安全 no-op 并返回 `ADM_ERROR_OK`。
- **配置优先级**：path 与内存 JSON 同时存在时，内存 JSON 优先，并通过既有 render result 日志记录
  warning。`matrix` 模式缺配置、或非 `matrix` 模式携带任一配置，均返回
  `ADM_ERROR_INVALID_ARGUMENT`。
- **严格 schema 与数学**：仅接受 `mradm.direct-speakers-matrix.v1`。每条 source route 必须恰好选择
  非空 `targets` 或 `mute:true`；有限正权重按 `sqrt(weight / sum)` 固定换算成等功率 gain。输入/输出标签
  复用 BS.2051 与 DAW alias 规范化，规范化后的重复项、未知或歧义目标、输出布局不匹配、非 LFE block
  未完全覆盖以及任何 LFE route 都是错误；未被素材使用的 route 只记录 warning。
- **后端边界**：EAR、SAF 与 Apple 扬声器离线/实时路径接受矩阵；`automatic` 选择到 EAR 的扬声器路径
  同样接受。Apple/SAF binaural 与 HOA 返回 `ADM_ERROR_UNSUPPORTED`。LFE 不进入矩阵，继续优先使用
  既有 `direct` / `split-power` 专用路由。
- **兼容性**：只追加 enum 值和 symbol，不改变 opaque struct、既有函数 signature 或旧 enum 数值；
  动态库 `SOVERSION` 继续为 1。旧调用方不设置新模式与配置时行为不变。

### v1.35.0（additive，向后二进制兼容，`SOVERSION` 仍为 1）

新增 producer-neutral 实时 Scene 输入与播放器 pull 输出。接口只描述 Renderer-native canonical Scene，
不记录、识别或推断 producer、codec、语言或项目来源。

- **新增 opaque handle**：`adm_scene_stream_t`；由 `adm_create_scene_stream` /
  `adm_destroy_scene_stream` 严格配对。`adm_scene_stream_config_t` 冻结输入/输出采样率、有界输入容量、
  输出 SPSC ring 与水位线；其中嵌入的 `adm_scene_renderer_config_t` 统一表达创建和热切换所需的 SAF
  renderer、布局、SOFA、spread、geometry、LFE routing 与 object smoothing。
- **新增 canonical Scene POD**：element descriptor、完整 object state、mono planar PCM、初始状态、
  sample-accurate metadata update 与原子 `SceneFrame`。state 包含 divergence azimuth/position range、
  channel-lock max distance，metadata update 显式携带 jump-position。所有非 opaque POD 首字段均为
  `struct_size`；POD 数组以首元素 `struct_size` 为 stride，同一数组每个元素尺寸必须相同。字符串与
  数组仅借用至当前调用返回；`configure_generation` / `submit` 返回前完成递归深拷贝。
- **语义身份与策略热替换**：element 可选携带 object ID/name、track UID、importance、dialogue ID 及
  content/programme ID/name 集合；相同非空 object ID 聚合为一个 AudioObject 语义组。新增
  `adm_scene_stream_set_semantic_policy_json`，接收完整 `mradm.semantic-policy.v1`，`NULL`/空串清除；
  revision 仅在 worker 成功接纳后发布到 status。Scene 与离线渲染共用 selector、规则顺序和变换实现；
  每次都从 producer canonical 基线重算，替换/清除用 20 ms 过渡，不累积旧策略。Scene v1.35 没有 HOA
  element role，因此 parser 接受的 `pack_format` 规则不会命中，并通过诊断报告。
- **renderer/SOFA 热切换**：新增 `adm_scene_stream_switch_backend`。新 renderer（含外部 SOFA）在调用线程
  同步加载、验证；只允许保持输入采样率及输出采样率/声道数不变。失败保留旧 renderer；成功从下一
  未渲染 worker slice 开始，在共享 resampler 前做 2048 输入帧双 renderer 交叉淡化。新 renderer 从
  当前 generation、producer canonical state、有效 policy 与 pose 快照初始化；已进入输出 ring 的音频
  不回溯重渲染。空 SOFA 路径恢复内置 KEMAR。
- **头部追踪**：新增 `adm_scene_stream_set_listener_orientation`，使用本体相同的 yaw/pitch/roll 与
  world→head 旋转；有效 `head_locked` 跳过旋转，零姿态保持未设置路径。头姿态更新后的 750 ms 内，
  worker 使用至多 512 输入帧 slice 和 2048 输出帧 lookahead；其它时候 slice 至多 1024 输入帧。
- **时间线与 backpressure**：`begin_epoch` 是同步 reset barrier，epoch 严格递增；generation 在首帧前
  配置且拓扑不可变；frame 必须连续，gap/overlap 需新 epoch。`submit(timeout_ms)` 明确返回 accepted、
  would-block、timed-out 或 closed，不丢弃已接受 frame。输入队列同时受 sample 与 owned-byte budget 限制。
- **播放器 pull**：输出固定为 interleaved normalized `f32`。`pull` 始终填满缓冲并把短缺尾部补零；
  buffering/underrun 的零不推进媒体位置。pull 路径不加锁、不分配、不做 I/O，也不写日志或错误字符串。
- **渲染与采样率**：metadata 在输入 sample domain 生效，动态 SAF backend 完成空间渲染后再经 PRIVATE
  libsamplerate 0.2.2（`SRC_SINC_MEDIUM_QUALITY`）转换（初始实现；后续按 [ADR 0011](0011-rust-fixed-rate-resampling.md)
  迁入 Rust rubato）；同采样率旁路。持续有理数 accumulator 保证
  EOS 总长为 `ceil((end-target) * output_rate / input_rate)`，不按 SceneFrame 独立取整。
- **线程模型**：同一 handle 允许 producer、audio-pull、status/log 轮询，以及 backend/policy/pose
  control 调用并发；控制值由 worker 在 slice 边界合并，连续更新采用最新值。create/destroy 不得与
  其它调用并发。播放器仍独占设备、播放状态、A/V 同步与主时钟。
- **兼容性**：`a1c774a`、`a6b90f3` 中的早期 Scene 形状从未发布，因此直接收口为上述 v1.35 表面，
  不增加 v1.36 兼容层或 `_ex` 入口。相对已发布 v1.34 仍只新增 enum、POD、opaque handle 与 symbol；
  没有改动 v1.34 或更早的布局、signature、enum 数值和 callback，`SOVERSION` 继续为 1。

### v1.36.0（additive，`SOVERSION` 仍为 1）

- 新增 `adm_scene_output_t`，将现有 Scene stream 接到系统空间音频、普通双耳设备或供测试使用的
  timed null device。输出句柄持有 engine 的共享所有权，销毁 stream 句柄后设备仍可安全释放。
- 每条 Scene stream 最多绑定一个设备消费者。绑定期间 `adm_scene_stream_pull` 与原始
  `adm_scene_stream_begin_epoch` 返回 invalid argument；通过 `adm_scene_output_begin_epoch`
  同步暂停设备、清空未播缓冲、重置 Scene，再由 producer 配置 generation 和补充帧。设备创建／
  绑定不得与原先的外部 pull 并发；原有未绑定设备的 v1.35 调用行为不变。
- 配置与状态采用 `struct_size` POD。公开播放、暂停、音量与状态查询；设备控制序列化，PCM 消费
  始终在 C++ 内，不回调调用方语言。创建和销毁不得与该句柄的其他调用重叠。
- 状态显式区分 `consumed_frames`、`presented_frames` 和 `queued_frames`，均为输出采样率下
  相对 epoch target 的媒体帧。ASBR 使用 PTS→媒体映射，零填充与传输空隙不推进媒体位置；
  miniaudio／Windows 使用上一 callback 的消费进度，`clock_kind` 明确说明非 DAC 精度。
- 新增 `adm_scene_stream_switch_backend_ex`，返回调用方持有的错误字符串，不操作共享借用错误缓存；
  下游可在独立加载线程准备 SOFA，同时继续提交音频和查询设备状态。

### v1.37.0（additive，`SOVERSION` 仍为 1）

- 新增 HpTF（耳机传输函数）补偿：`adm_hptf_preamp_mode_t`、`adm_hptf_config_t`、`adm_hptf_info_t`，
  以及 `adm_monitor_set_hptf` / `adm_monitor_get_hptf_info` / `adm_scene_output_set_hptf` /
  `adm_scene_output_get_hptf_info`。两条实时路径共用同一组配置与信息结构。
- 首发只支持 AutoEq 的 ParametricEQ 文本（biquad 级联）。`profile_path` 为 `NULL` 或 `""` 表示关闭，
  沿用 `adm_render_options_set_sofa_path` 的清空约定。文件解析与系数设计在调用线程同步完成，
  坏文件直接返回错误码，绝不打扰音频线程。
- 两个结构体都以 `struct_size` 打头，读侧沿用 `adm_monitor_set_overrides` 的 `has_field(offset,size)`
  惯例：`struct_size` 不含 `preamp_mode` 的老调用方按 `ADM_HPTF_PREAMP_WARN_ONLY` 处理，
  不含 `revision` 的按 0 处理。`reserved_v1_37` 复刻 `reserved_v1_29` 的做法占住尾部填充，
  并由 C 消费者测试的 `static_assert` 守护偏移（`c_api_fixture_test.cpp`，R3 E 起为 `c_api_consumer_test.cpp`）。
- 状态经独立的 `*_get_hptf_info` 读取，而不是在 `adm_monitor_status_t` 上再做一次 `struct_size`
  迁移；顺带给 `max_response_db` / `auto_trim_db` 一个自然归宿，供 UI 提示曲线可能削波。
- 作用域刻意限定在**设备绑定的双声道耳机馈送**：多声道扬声器输出与系统空间音频（多声道床交由 OS
  做 HRTF）返回 `ADM_ERROR_UNSUPPORTED`，裸 `adm_scene_stream_pull` 的调用方不受影响。
  **不新增任何 `RenderOptions` 字段**——那会漏进 `adm_render_file` 与 CLI，污染离线母版。
- HpTF 是听者侧补偿，因此不影响 LUFS 表（换耳机不该改变节目响度读数），但影响 peak/RMS。
- `mradm.output-formats` 与 `mradm.render-support-matrix` 的 `features` 增加布尔字段 `hptf`；
  additive 字段不 bump schema_version。
- ASBR 以有界定时器补缓存，设备欠载仅统计实际缓冲停顿，不把补缓存时的空读计为播放欠载。
- `ended` 表示设备已呈现最后有效媒体帧，而不是 Scene worker 已结束。ASBR 支持不足 1024 帧
  的尾部和不足预填充水位的短片；补齐传输块和必要预填充静音不增加媒体长度。
- Windows system-spatial 的动态扩展扬声器按所选几何表生成位置；静态对象仍使用 OS 具名槽位。
  独立的可选 AirPods polling shim 属于平台辅助库，CoreMotion 不链接进入渲染核心。

### v1.38.0（additive，`SOVERSION` 仍为 1）

- 新增 `adm_hptf_band_type_t`、`adm_hptf_band_t`、`adm_hptf_parameters_t`，以及
  `adm_monitor_set_hptf_parameters` / `adm_scene_output_set_hptf_parameters`。提交完整的
  无采样率 PEQ 参数快照，核心在返回前完成校验、系数设计与复制，调用方随后可释放输入数组。
- 新增 `adm_hptf_parse_parametric_eq`：纯内存 AutoEq 文本导入，调用方先查询段数，再用自行持有的
  缓冲区接收参数。容量不足返回 `INVALID_ARGUMENT` 并告知所需段数，不产生部分数组写入。
- 新结构体以 `struct_size` 开头，滤波器数组按调用方的元素尺寸步进；保留显式对齐填充，
  输出仅写入已知字段。非法类型、非有限数值、数组尺寸和指针错误均在发布前拒绝。
- `adm_hptf_config_t`、`adm_hptf_info_t` 和 v1.37 函数签名、布局不变。文件入口解析后转调
  同一参数应用路径。`hptf_info.applied_revision` 仍表示淡化完成后的实际版本。
- C++ 在 `adm/hptf.h` 公开参数模型与 `parse_hptf_parametric_eq`。Monitor 保留参数副本，
  引擎/设备重建时按新采样率重新设计；保存用户配置仍由客户端负责。

## opaque 指针与 callback 生命周期

`adm_context_t`、`adm_render_result_t` 是 opaque pointer，调用方不应直接 dereference 或假设大小。生命周期约定：

- **创建/销毁配对**：`adm_create_context` ↔ `adm_destroy_context`，`adm_render_*` 返回的 `adm_render_result_t**` ↔ `adm_destroy_render_result`。调用方必须严格配对。
- **线程亲缘性**：实验期暂不承诺多线程安全；稳定期至少承诺"不同 context 跨线程安全，单个 context 单线程使用"。如未来要支持单 context 跨线程，由独立 ADR 决定。
- **callback 生命周期**：`adm_progress_cb` / `adm_progress_v2_cb` 仅在对应函数调用期间被调用；调用方可保证 callback 和 `user_data` 在该期间有效，无需考虑函数返回后的异步回调（除非未来明确引入异步 API）。v2 事件里的 `message` 指针同样只在 callback 调用期间有效。
- **字符串所有权（句柄持有）**：返回 `const char*` 的函数（如 `adm_render_result_message`、`adm_render_result_log_entry` 写出的 module/message）保证字符串在对应 opaque 句柄被 destroy 前有效；调用方不得 free 该指针。
- **字符串所有权（调用方持有，v1.1 起）**：经 `char**` 出参返回**堆字符串**的函数（如 `adm_inspect_file_json`）把所有权转移给调用方；调用方必须、且只能用 `adm_free_string` 释放（不得用 `free()`/`delete`，因为分配器由 ABI 一侧决定）。`adm_free_string(NULL)` 是安全 no-op。未来其它返回堆字符串的函数复用同一释放函数。

这些约定写入 `include/adm/c_api.h` 的注释中。

## 实验期注意事项（M2/M3 中要做的事）

虽然实验期允许自由改动，但仍应：

- 每次破坏性变更在 commit message 注明，便于绑定方追踪。
- 不无缘无故改名；如有更好命名，借 M3 切到 v1 时一次性整理。
- 实验期内已有的 6 个函数应视为"基本形状已定"，新增函数倾向于追加而非替换。
- M3 切 v1 前做一次 ABI review，列出所有不满意的 signature 并一次性修正，避免 v1 出生就带历史包袱。

## 写法约束

- `include/adm/c_api.h` 不得引入额外 include（保持 `#include <stddef.h>` 等 C 标准头之内）。
- 公共 C ABI 函数实现统一在 `src/adm_c_api/adm_c_api.cpp`，全部标 `noexcept`。
- `static_assert(sizeof(adm_error_code_t) == sizeof(int), ...)` 类断言用于跨编译器 enum 大小一致性。
- SONAME 升级（破坏 ABI）必须配套 CHANGELOG（暂未引入，M3 时补）和 deprecation 周期说明。

## 影响

- `include/adm/c_api.h` 在本 ADR 接受后立即添加"experimental"状态注释；阶段 2 的版本宏在 M3 切 v1 时再添加。
- `CMakeLists.txt` 暂不设置 SOVERSION（实验期不发布稳定 SO）；M3 切 v1 时按本 ADR 模板补。
- 后续如有新增 ABI 函数，commit message 注明"experimental"标签，便于过滤。
- M3 切 v1 时需发起 "API v1 freeze" review，列出所有 deprecated/未删除项，并更新本 ADR 状态为 "M3 完成后切阶段 2"。

## 后果

优点：

- 实验期保留足够灵活性，避免过早承诺。
- 稳定期规则明确，绑定方可依靠 semver 做兼容矩阵。
- 与 ADR 0002（Rust-friendly）配合，未来 Rust 绑定可直接复用 v1 ABI。

代价：

- 实验期内绑定方需要紧跟 commit；早期 GUI/Swift 绑定属于"协作开发"而非"消费稳定 API"。
- 稳定期需要严格执行兼容规则，contributor 修改公共头时要 review。
- Deprecation 周期意味着即使决定删除的函数也要保留代码几个版本，增加少量维护负担。

## 风险

- **过早切 v1**：M3 跑通但还未充分使用就切 v1，可能很快发现 ABI 不合理。缓解：M3 切 v1 前做一次 ABI review；如发现重大缺陷，允许推迟到 M4。
- **实验期被外部依赖**：第三方在 0.x 时期就把 ABI 当稳定用。缓解：header 顶部明确写 experimental；初次外部接入前主动提醒。
- **deprecation 周期过长**：保留 deprecated 函数久了变成 dead code。缓解：major 版本升级时一次性清理。

## 参考资料

- 现行 C ABI：`include/adm/c_api.h`、`src/adm_c_api/adm_c_api.cpp`
- 错误码 enum 与 C++ 错误模型的映射：ADR 0005
- Rust-friendly 边界要求：ADR 0002
- 领域模型边界（C ABI 不暴露第三方类型）：ADR 0003
- semver 规范：https://semver.org/lang/zh-CN/
- Linux SONAME 实践：https://tldp.org/HOWTO/Program-Library-HOWTO/shared-libraries.html

### Scene 动态字段期限修正

producer 的 changed-fields 与语义策略耦合引发的额外字段共同确定有效更新范围，
不能把单个字段事件无条件扩展为完整目标更新。`head_locked` 在事件采样处离散切换，
即使同一事件还携带位置/增益 ramp，也不等待 ramp 结束。双耳连续字段各自保留期限，
VBAP 声像和内容电平分别渐变；跟踪字段在 VBAP 中仍中性，不重启其它渐变。
此修正不增加或改变 C ABI 布局、函数或枚举数值，使用现有 Scene 状态字段。

### v1.39.0（additive，向后二进制兼容）

新增 `adm_scene_output_set_hptf_ex`：文件读取、解析与系数设计不持有输出控制/错误互斥锁，
可与 Scene 提交、状态查询、暂停、音量、头追和 epoch reset 并发。调用方保持输出存活并串行化
profile setter，以保留请求次序；错误通过 `out_error` 独立返回，用 `adm_free_string` 释放。
既有 v1.37 setter 和结构体布局不变。

### v1.40.0（additive，向后二进制兼容）

- 新增独立 opaque `adm_osc_head_tracking_t` 与 create/start/stop/destroy、姿态／状态轮询和错误查询。
  接收器只绑定 IPv4 回环，默认 9000；不持有或调用 Monitor、Scene、音频设备或 GUI。
- 新增以 `struct_size` 开头的配置、姿态和状态结构，固定宽度类型与显式对齐填充；v1.40 大小分别为 8／80／64 字节。
  容量不足拒绝且不部分写入；只写已知字段，保留较大调用方结构的未知尾部。
- UDP 解析与最新快照存储在后台完成，无调用方回调。500 ms 无有效包后保留朝向并标 stale，恢复增加计数。
  宿主负责回正、平滑、来源仲裁及向既有 listener orientation 接口提交；已有函数、枚举数值、布局和 SONAME 不变。
- 详见[原生 OSC 接收接口](../architecture/OSC_HEAD_TRACKING_API.md)。本轮接口实现独立于 GUI 适配。

### v1.41.0（additive，向后二进制兼容）

- 新增 `adm_head_tracking_pose_v2_t`（136 字节）和 `adm_osc_head_tracking_get_pose_v2`。
  外层 struct_size、协议版本、内嵌旧 80 字节 pose，以及源会话／序号、源接收纳秒、采样毫秒、kind 和时钟代次。
  从一个快照原子复制，输出容量检查和未知尾部保留规则沿用 v1.40。旧配置／姿态／状态及 getter 均保持布局和语义。
- OSC v2 使用固定 int64 时间字段；设备日历、源主机单调时钟、接收端单调时钟分别暴露，不伪装成同步时间或延迟。
- 同源拒绝重复／倒退序号、倒退接收时间、同代次不递增采样时间；新会话和时钟代次显式标记。
  迟到／重放包不能刷新 500 ms 活动状态；最多保留 16 个退出会话。v1 继续可用，GUI 和音频管线未适配或改动。
- SOVERSION、既有函数签名和枚举数值不变；详见[原生接口](../architecture/OSC_HEAD_TRACKING_API.md)。

### v1.42.0：维护者授权统一未发布的头追草案

维护者明确确认 PoseBridge 为私有、无实际消费者，新增头追接口尚未作为正式接口交付；本轮允许对这部分草案同步重整。
这是仅限头追草案的例外，不改变既有音频 C ABI 的稳定性规则或 SONAME。

- 统一 current PoseBridge 协议 3；删除 /v1、/v2 地址兼容、旧 get_pose_v2 和旧头追布局。
- 当前 config／pose／status 为 16／160／120 字节（支持的 64 位平台），新增来源过滤、发送包序号、参考／元数据版本、源停留时间与独立心跳统计。
- 新增 adm_osc_head_tracking_snapshot_json：原子复制完整快照，char** 输出由 adm_free_string 释放，失败置 NULL。
- 调用方同步升级头文件／库并检查 ABI；其余音频函数签名、结构、枚举和错误码均保持。
- 实现与验收见[当前头追接口](../architecture/OSC_HEAD_TRACKING_API.md)。

### v1.43.0：独立 Triple Balance 离线后端

- 在 `adm_renderer_t` 末尾追加 `ADM_RENDERER_TRIPLE_BALANCE = 7`，既有枚举值、函数、结构布局和 SONAME 不变。
- options setter、capabilities、layouts 和 render-support-matrix 统一识别 `triple-balance`；GUI 批量渲染映射到同一枚举。
- 该后端仅支持已验证的 Cartesian / 7.1.2 bed 离线范围；不宣称实时流、HOA、channelLock 或 divergence 支持。
- 删除原 C++ `SpeakerPannerMode` 和 CLI `--speaker-panner`。此前它们未进入稳定 C ABI，且维护者要求不保留旧入口。
- 实现边界和命名来源见 [Triple Balance](../architecture/TRIPLE_BALANCE_RENDERER.md)。

### v1.44.0（additive，`SOVERSION` 仍为 1）

- Scene 创建与后端热切换接受已有 `ADM_RENDERER_TRIPLE_BALANCE=7`；公开符号、POD
  布局、函数签名及 enum 数值不变。输入和边界见 [Triple Balance](../architecture/TRIPLE_BALANCE_RENDERER.md)。
- Scene 使用输入采样时钟与独立位置／尺寸／增益 ramp，不继承文件路径的 512 帧元数据网格。
  既有文件渲染与 monitor 行为保持。新能力可通过 API minor >= 44 识别。
- 非法配置同步返回；已提交状态的不支持语义通过 worker FAILED 状态和诊断报告。
  候选后端失败保留原后端，沿用已有交叉淡化及输出格式约束。
