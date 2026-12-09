#pragma once

#include <stdint.h>

/*
 * MacinRender ADM C ABI — stable v1.
 *
 * STATUS: stable — 自 v1.0.0 起承诺向后二进制兼容。
 * 兼容规则：允许追加新函数、enum 末尾新值、opaque struct 内部变化；
 *            禁止修改现有 signature、enum 已有值、callback 形参。
 *            破坏性变更须发布 v2.0.0 并更新 SONAME。
 * 完整策略：docs/adr/0007-c-abi-stability-policy.md
 *
 * v1.1 新增（additive，SOVERSION 不变）：
 *   adm_renderer_t, adm_output_bit_depth_t, adm_speaker_spread_mode_t,
 *   adm_binaural_spread_mode_t, adm_iamf_container_t,
 *   adm_render_options_t + builder/setter/destroy,
 *   adm_render_file_ex, adm_render_result_output_path/loudness_lufs/peak_dbtp,
 *   adm_scene_info_t + adm_probe_file + accessors,
 *   adm_log_level_t + adm_render_result_log_count/log_entry,
 *   adm_inspect_file_json + adm_free_string, adm_capabilities_json,
 *   adm_layouts_json, adm_inspect_file_xml, adm_policy_template_json.
 *
 * v1.2: adm_render_options_set_render_start_sec / adm_render_options_set_render_end_sec.
 * v1.3: adm_render_options_set_final_gain_db.
 * v1.4: adm_cancel_token_t + adm_create_cancel_token / adm_cancel / adm_reset_cancel_token /
 *   adm_destroy_cancel_token, adm_render_options_set_cancel_token.
 * v1.5: adm_render_options_set_semantic_policy_json, adm_render_options_set_capture_semantic_report,
 *   adm_render_result_semantic_report_json.
 * v1.6: adm_output_formats_json.
 * v1.7: adm_render_stage_t + adm_render_stage_from_string.
 * v1.8: adm_preview_session_t + adm_create_preview_session / adm_preview_render_window / adm_destroy_preview_session.
 * v1.9 新增：adm_apac_container_t + adm_render_options_set_apac_container.
 *
 * v1.10 新增（additive，SOVERSION 不变）：
 *   adm_progress_operation_t + adm_progress_event_v2_t + adm_progress_v2_cb,
 *   adm_render_file_ex2, adm_preview_render_window_v2.
 * v1.11 新增：ADM_RENDERER_SAF_BINAURAL。
 * v1.12 新增：adm_render_support_matrix_json.
 * v1.13 新增：adm_export_file.
 *
 * v1.14 新增：adm_render_options_set_iamf_layers.
 *
 * v1.15 新增（additive，SOVERSION 不变）：
 *   adm_monitor_t + adm_create_monitor / adm_destroy_monitor / adm_monitor_play /
 *   adm_monitor_pause / adm_monitor_seek / adm_monitor_set_loop / adm_monitor_get_status /
 *   adm_monitor_get_levels / adm_monitor_log_count / adm_monitor_log_entry
 *   (实时监听引擎；状态/电平/日志均轮询，无回调)。
 *
 * v1.16 新增（additive，SOVERSION 不变）：
 *   adm_monitor_override_t + adm_monitor_set_overrides（实时按对象覆盖；gain 经短采样斜坡生效；
 *   SAF binaural 合并 diffuse/extent/divergence 目标并交叉淡化新旧 DSP 状态）。
 *   adm_monitor_status_t 追加 override_revision 字段（struct_size 向后兼容）。
 *
 * v1.17 新增（additive，SOVERSION 不变）：
 *   adm_monitor_switch_backend（实时热切换渲染后端 / 布局，带短交叉淡化。立体声监听下
 *   可把多声道 / HOA 折叠为立体声；非立体声监听且声道数不同、或采样率不同则返
 *   ADM_ERROR_UNSUPPORTED）。
 *
 * v1.18 新增（additive，SOVERSION 不变）：
 *   adm_monitor_levels_t 追加 momentary_lufs / shortterm_lufs / integrated_lufs 字段
 *   （监听输出的实时 LUFS，ITU-R BS.1770，经 libebur128；静音 / 低于门限时为 -inf。
 *   integrated 在每次 seek 后重新累计）。struct_size 守护：旧调用方按其 sizeof 仅读取
 *   已有字段，新字段仅在 struct_size 覆盖其偏移时写入。
 *
 * v1.19 新增（additive，SOVERSION 不变）：
 *   adm_monitor_override_t 追加 extent_width_scale / extent_height_scale / extent_depth_scale
 *   字段（在公共 extent_scale 之上对 width / height / depth 分别再缩放，实现 extent 三轴
 *   独立调节）。struct_size 守护：旧调用方按其 sizeof 仅传至 divergence_scale，缺省的三轴
 *   乘子按 1.0 处理（等价旧行为）；新字段仅在 struct_size 覆盖其偏移时读取。
 *
 * v1.20 新增（additive，SOVERSION 不变）：
 *   adm_monitor_override_t 追加 speaker_label 字段（const char*，可选 DirectSpeakers 声道过滤）。
 *   非空时该 override 只作用于 speaker label 匹配的那个声床声道，使单个声床（一个 audioObject、
 *   多声道）可按声道独立调 gain；NULL / "" 表示整对象（旧行为）。与导出端语义策略的
 *   DirectSpeakers speaker_label 过滤一致。struct_size 守护：旧调用方不带此字段按整对象处理。
 *
 * v1.21 新增（additive，SOVERSION 不变）：
 *   实时监听的输出设备选择。adm_monitor_output_devices_json 枚举系统播放设备（JSON 数组
 *   [{id,name,default}]，id 为不透明 token，需 adm_free_string 释放）。adm_create_monitor_ex
 *   在 adm_create_monitor 基础上增加 device_id 形参（NULL/"" = 默认设备）。
 *   adm_monitor_set_output_device 在播放中即时切换输出设备（保留播放头 / 播放态 / 后端 / 覆盖，
 *   设备重开有短暂间隙、无交叉淡化）。旧 adm_create_monitor 等价于 device_id=NULL。
 *
 * v1.22 新增（additive，SOVERSION 不变）：
 *   实时听者头部朝向（头追踪 / 手动自由视角）。adm_monitor_set_listener_orientation 以
 *   yaw/pitch/roll（度）即时设置监听听者朝向。Apple 双耳后端（HeadYaw/Pitch/Roll 全局 AU 参数，
 *   廉价、无 re-prepare）与 SAF 双耳后端（逐源 HRTF 方向旋转）实装；其它后端忽略。朝向在下个 worker 块边界生效，且跨
 *   后端热切换 / 输出设备切换保留。yaw +左（与 ADM 方位一致），pitch +上,roll 跟随单元符号。
 *
 * v1.23 新增（additive，SOVERSION 不变）：
 *   adm_monitor_override_t 追加 head_locked 字段（int32）。0=scene/world-relative（参与头追踪）;非 0=
 *   head-locked（相对听者固定,头追踪不移动它,如旁白/音乐）。按声道解析（整对象 vs speaker_label）,
 *   Apple 监听后端（per-bus 头朝向补偿）与 SAF binaural 后端实装,其它后端忽略。struct_size 守护:旧调用方按 0 处理。
 *
 * v1.24 新增（additive，SOVERSION 不变）：
 *   adm_render_options_set_monitor_system_spatial：实时监听走系统空间音频 —— 把多声道监听输出
 *   交给操作系统做 HRTF，而非在原始输出设备上做立体声下混。需受支持的多声道扬声器 output_layout。
 *   macOS 经 AVSampleBufferAudioRenderer（5.1…22.2，含动态头追踪）；Windows 经 ISpatialAudioClient
 *   （Windows Sonic / Dolby Atmos / DTS 头戴；7.1.4 / 5.1.4 / 5.1；静态空间化，无 OS 头追，需在
 *   声音设置启用某空间音频格式，否则监听返回 unsupported）；其它平台 / 离线渲染忽略。
 *   enabled：1=系统空间化，0=立体声下混（默认）。
 *
 * v1.25 新增（additive，SOVERSION 不变）：
 *   adm_context_last_error_message. 返回最近一次 context 级失败的详细错误信息,供 GUI 在
 *   adm_create_monitor_ex 等只返回错误码的入口失败后显示诊断。
 *
 * v1.26 新增（additive，SOVERSION 不变）：
 *   adm_monitor_last_error_message. 返回最近一次 monitor 级失败的详细错误信息,供 GUI 在
 *   adm_monitor_switch_backend / adm_monitor_set_output_device / seek 等只返回错误码的入口失败后显示诊断。
 *
 * v1.27 新增（additive，SOVERSION 不变）：
 *   adm_render_options_set_apple_speaker_rendering_flags. 可选恢复 Apple AUSpatialMixer 扬声器
 *   InterAuralDelay + DistanceAttenuation flags（旧行为）；默认关闭以匹配 ADM/SAF 增益语义。
 *
 * v1.28 新增（additive，SOVERSION 不变）：
 *   普通多声道 WAVE 输入：adm_render_options_set_input_layout、
 *   adm_render_options_set_input_channel_labels、adm_input_layouts_json。
 *
 * v1.29 新增（additive，SOVERSION 不变）：
 *   adm_monitor_override_t 追加 mute 字段。非 0 将对象或 DirectSpeakers 声道设为静音，
 *   gain_db 在该状态下忽略。reserved_v1_29 把 mute 放到旧结构 sizeof 之后，避免旧调用方
 *   末尾对齐填充中的未定义字节被读取。struct_size 未覆盖 mute 时按 0 处理。
 *
 * v1.30 新增 adm_lfe_routing_mode_t 及其 setter，22.2 支持 direct 与 split-power。
 * v1.31 新增 adm_speaker_geometry_t 及其 setter，EAR / SAF 支持 standard 和 apple 预设。
 *
 * v1.32 新增（additive，SOVERSION 不变）：
 *   adm_direct_speakers_routing_mode_t +
 *   adm_render_options_set_direct_speakers_routing_mode。SAF / Apple DirectSpeakers 可在
 *   label（标签直达）与 position（按标称坐标空间化）之间切换。
 *
 * v1.33 新增（additive，SOVERSION 不变）：
 *   adm_monitor_override_t 追加 head_locked_valid。新调用方以 0 表示继承 ADM block，
 *   非 0 表示采用既有 head_locked；旧 struct_size 继续按 v1.23 的显式 0/非 0 语义解析。
 *
 * v1.34 新增（additive，SOVERSION 不变）：
 *   DirectSpeakers routing 追加 matrix=3，并新增 path / 内存 JSON setter；EAR / SAF /
 *   Apple 扬声器输出可按稀疏标签矩阵做一对多等功率直达。GUI 接入后置。
 *
 * v1.35 新增（additive，SOVERSION 不变）：
 *   producer-neutral realtime Scene C ABI。adm_scene_stream_t 接收同步借用的 mono planar
 *   float32 SceneFrame（Objects / DirectSpeakers / LFE + sample-accurate metadata），在返回前
 *   深拷贝到有界队列，并由 SAF VBAP / SAF binaural worker 渲染；播放器通过无锁
 *   adm_scene_stream_pull 拉取最终 interleaved float32 PCM。同版本直接包含 renderer/SOFA
 *   热切换、听者朝向/头追与 mradm.semantic-policy.v1 热替换；接口不携带
 *   codec/source provenance。
 *
 * v1.36 新增：adm_scene_output_t 绑定 Scene stream 并独占 PCM 消费，提供系统空间音频／
 *   双耳设备输出、播放/暂停/音量、设备与 Scene 协同 epoch reset，以及独立的已消费／
 *   已呈现媒体帧。原始 stream pull/reset 在设备绑定期间拒绝第二条消费路径。
 *
 * v1.37 新增：HpTF（耳机传输函数）补偿。adm_hptf_config_t / adm_hptf_info_t 与
 *   adm_monitor_set_hptf / adm_monitor_get_hptf_info / adm_scene_output_set_hptf /
 *   adm_scene_output_get_hptf_info。加载 AutoEq ParametricEQ 文本，实时应用到**设备绑定的
 *   双声道耳机馈送**上；profile_path 为 NULL/"" 表示关闭（精确直通）。切换 profile 走短交叉
 *   淡化，不中断播放；即时生效（不等 ring 排空），且能跨后端/输出设备切换存活。
 *   HpTF 是听者侧补偿，**刻意不影响 LUFS 表**（换耳机不该改变节目响度读数），但会影响
 *   peak/RMS（它们反映设备实际收到的信号）。多声道扬声器输出与系统空间音频返回
 *   ADM_ERROR_UNSUPPORTED——那些路径上最终 2ch 耳机信号不由本库生成。
 *
 * v1.38 新增：adm_hptf_band_t / adm_hptf_parameters_t、AutoEq 内存文本解析、Monitor/Scene
 *   结构化参数更新接口。实时编辑不需要临时文件；v1.37 文件接口和布局保持兼容。
 *
 * v1.39 新增：adm_scene_output_set_hptf_ex，准备补偿时不阻塞 Scene 输出控制，错误消息由调用方持有。
 *
 * v1.40 新增：独立 OSC 头部姿态接收器，回环 UDP、最新快照和状态轮询；不依赖 GUI 或音频设备。
 * v1.41 新增：OSC 时间元数据草案。
 * v1.42：统一未发布头追接口与 PoseBridge 协议 3，来源过滤、状态心跳和 JSON 快照；其余音频 ABI 不变。
 * v1.43：新增独立离线 ADM_RENDERER_TRIPLE_BALANCE（7）；既有枚举值和结构布局不变。
 * v1.44：Scene stream 支持 Triple Balance，采样精确更新；既有 enum/POD/函数布局不变。
 * v1.45：新增 Triple Balance 模式 setter；D mode 为 48 kHz / 9.1.6、22.2 离线相干尺寸模式。
 * v1.50 新增：左右独立 HpTF 文件/内存配置与双耳状态；共同 auto_trim、完整快照和单一 revision。
 * v1.54 支持实测几何，v1.55 扩展至 Triple Balance，v1.56 增加四套 Windows 几何预设。见 CLI_USAGE.md。
 */

/* ── Version macros ──────────────────────────────────────────────────────── */

#define ADM_API_VERSION_MAJOR 1
#define ADM_API_VERSION_MINOR 56
#define ADM_API_VERSION_PATCH 0
#define ADM_API_VERSION ((ADM_API_VERSION_MAJOR * 10000) + (ADM_API_VERSION_MINOR * 100) + ADM_API_VERSION_PATCH)

/* ── Deprecation helper ───────────────────────────────────────────────────── */
#if defined(__GNUC__) || defined(__clang__)
#define ADM_API_DEPRECATED(msg) __attribute__((deprecated(msg)))
#elif defined(_MSC_VER)
#define ADM_API_DEPRECATED(msg) __declspec(deprecated(msg))
#else
#define ADM_API_DEPRECATED(msg)
#endif

/* ── Exception boundary ───────────────────────────────────────────────────── */
#ifdef __cplusplus
#define ADM_API_NOEXCEPT noexcept
#else
#define ADM_API_NOEXCEPT
#endif

/* ── C linkage ───────────────────────────────────────────────────────────── */

#ifdef __cplusplus
extern "C" {
#endif

/* ── Opaque types ────────────────────────────────────────────────────────── */

typedef struct adm_context_t adm_context_t;
typedef struct adm_render_result_t adm_render_result_t;
typedef struct adm_render_options_t adm_render_options_t;   /* v1.1 */
typedef struct adm_scene_info_t adm_scene_info_t;           /* v1.1 */
typedef struct adm_cancel_token_t adm_cancel_token_t;       /* v1.4 */
typedef struct adm_preview_session_t adm_preview_session_t; /* v1.8 */
typedef struct adm_scene_stream_t adm_scene_stream_t;       /* v1.35 */

/* ── Error codes ─────────────────────────────────────────────────────────── */
/*
 * Stable: existing values must not be renumbered or removed.
 * New values may be appended before the closing brace in minor versions.
 */
typedef enum adm_error_code_t {
    ADM_ERROR_OK = 0,
    ADM_ERROR_INVALID_ARGUMENT = 1,
    ADM_ERROR_UNSUPPORTED = 2,
    ADM_ERROR_IO = 3,
    ADM_ERROR_RENDER_FAILED = 4,
    ADM_ERROR_CANCELLED = 5,
    ADM_ERROR_INTERNAL = 6
} adm_error_code_t;

#ifdef __cplusplus
static_assert(sizeof(adm_error_code_t) == sizeof(int), "adm_error_code_t must be int-sized for stable ABI");
#endif

/* ── v1.1 enums ──────────────────────────────────────────────────────────── */
/*
 * All v1.1 enums follow the same stability contract as adm_error_code_t:
 * existing values are frozen; new values may be appended in minor versions.
 * Booleans are expressed as int (0/1) throughout this header.
 */

typedef enum adm_renderer_t {
    ADM_RENDERER_AUTOMATIC = 0,
    ADM_RENDERER_EAR = 1,
    ADM_RENDERER_SAF = 2,
    ADM_RENDERER_HOA = 3,
    ADM_RENDERER_APPLE = 4,
    ADM_RENDERER_BINAURAL = 5,
    ADM_RENDERER_SAF_BINAURAL = 6,
    ADM_RENDERER_TRIPLE_BALANCE = 7, /* Cartesian room renderer; Scene support since v1.44 */
    ADM_RENDERER_ROOM_BINAURAL = 8   /* native 48 kHz room + 3DoF, since v1.46 */
} adm_renderer_t;

typedef enum adm_output_bit_depth_t {
    ADM_BIT_DEPTH_F32 = 0,
    ADM_BIT_DEPTH_I24 = 1,
    ADM_BIT_DEPTH_I16 = 2
} adm_output_bit_depth_t;

typedef enum adm_speaker_spread_mode_t {
    ADM_SPEAKER_SPREAD_AUTOMATIC = 0,
    ADM_SPEAKER_SPREAD_NONE = 1,
    ADM_SPEAKER_SPREAD_MDAP = 2
} adm_speaker_spread_mode_t;

typedef enum adm_triple_balance_mode_t {
    ADM_TRIPLE_BALANCE_STANDARD = 0,
    ADM_TRIPLE_BALANCE_D = 1,
} adm_triple_balance_mode_t;

typedef enum adm_binaural_spread_mode_t {
    ADM_BINAURAL_SPREAD_AUTOMATIC = 0,
    ADM_BINAURAL_SPREAD_NONE = 1,
    ADM_BINAURAL_SPREAD_CLOUD = 2,
    ADM_BINAURAL_SPREAD_SAF_SPREADER = 3
} adm_binaural_spread_mode_t;

typedef enum adm_iamf_container_t { ADM_IAMF_CONTAINER_OBU = 0, ADM_IAMF_CONTAINER_MP4 = 1 } adm_iamf_container_t;

typedef enum adm_apac_container_t { ADM_APAC_CONTAINER_MPEG4 = 0, ADM_APAC_CONTAINER_CAF = 1 } adm_apac_container_t;

/* 22.2 dual-LFE routing. v1.30 */
typedef enum adm_lfe_routing_mode_t {
    ADM_LFE_ROUTING_DIRECT = 0,
    ADM_LFE_ROUTING_SPLIT_POWER = 1
} adm_lfe_routing_mode_t;

/* Effective output-speaker coordinates for software speaker renderers. v1.31 */
typedef enum adm_speaker_geometry_t {
    ADM_SPEAKER_GEOMETRY_STANDARD = 0,
    ADM_SPEAKER_GEOMETRY_APPLE = 1,
    ADM_SPEAKER_GEOMETRY_WINDOWS_SPATIAL_OFF = 2,
    ADM_SPEAKER_GEOMETRY_WINDOWS_SONIC = 3,
    ADM_SPEAKER_GEOMETRY_DOLBY_ATMOS_HEADPHONES = 4,
    ADM_SPEAKER_GEOMETRY_DTS_HEADPHONE_X = 5
} adm_speaker_geometry_t;

/* DirectSpeakers routing. matrix is available on EAR / SAF / Apple speaker outputs. v1.32/v1.34 */
typedef enum adm_direct_speakers_routing_mode_t {
    ADM_DIRECT_SPEAKERS_ROUTING_AUTOMATIC = 0,
    ADM_DIRECT_SPEAKERS_ROUTING_LABEL = 1,
    ADM_DIRECT_SPEAKERS_ROUTING_POSITION = 2,
    ADM_DIRECT_SPEAKERS_ROUTING_MATRIX = 3
} adm_direct_speakers_routing_mode_t;

/* Severity of a captured diagnostic log entry (see adm_render_result_log_entry). */
typedef enum adm_log_level_t {
    ADM_LOG_DEBUG = 0,
    ADM_LOG_INFO = 1,
    ADM_LOG_WARNING = 2,
    ADM_LOG_ERROR = 3
} adm_log_level_t;

/* Render pipeline stage, the enum form of the `stage` string passed to
 * adm_progress_cb. Obtain it with adm_render_stage_from_string(stage) inside the
 * callback for phase-based progress UI / localization without string matching.
 * ADM_STAGE_UNKNOWN is returned for a NULL or unrecognized string. v1.7 */
typedef enum adm_render_stage_t {
    ADM_STAGE_UNKNOWN = 0,
    ADM_STAGE_VALIDATING = 1,
    ADM_STAGE_PROBING = 2,
    ADM_STAGE_IMPORTING_SCENE = 3,
    ADM_STAGE_PLANNING = 4,
    ADM_STAGE_RENDERING = 5,
    ADM_STAGE_POST_PROCESSING = 6,
    ADM_STAGE_FINISHED = 7
} adm_render_stage_t;

/* Fine-grained progress operation within a render stage. v1.10 */
typedef enum adm_progress_operation_t {
    ADM_PROGRESS_OPERATION_UNKNOWN = 0,
    ADM_PROGRESS_OPERATION_VALIDATE_REQUEST = 1,
    ADM_PROGRESS_OPERATION_PROBE_INPUT = 2,
    ADM_PROGRESS_OPERATION_IMPORT_SCENE = 3,
    ADM_PROGRESS_OPERATION_APPLY_SEMANTIC_POLICY = 4,
    ADM_PROGRESS_OPERATION_PLAN_RENDER = 5,
    ADM_PROGRESS_OPERATION_PREPARE_BACKEND = 6,
    ADM_PROGRESS_OPERATION_RENDER_AUDIO = 7,
    ADM_PROGRESS_OPERATION_TRIM_OUTPUT = 8,
    ADM_PROGRESS_OPERATION_APPLY_GAIN = 9,
    ADM_PROGRESS_OPERATION_CONVERT_BIT_DEPTH = 10,
    ADM_PROGRESS_OPERATION_ENCODE_FLAC = 11,
    ADM_PROGRESS_OPERATION_ENCODE_OPUS = 12,
    ADM_PROGRESS_OPERATION_ENCODE_APAC = 13,
    ADM_PROGRESS_OPERATION_ENCODE_IAMF = 14,
    ADM_PROGRESS_OPERATION_PACKAGE_IAMF_MP4 = 15,
    ADM_PROGRESS_OPERATION_WRITE_METADATA = 16,
    ADM_PROGRESS_OPERATION_FINISH = 17
} adm_progress_operation_t;

#ifdef __cplusplus
static_assert(sizeof(adm_renderer_t) == sizeof(int));
static_assert(sizeof(adm_output_bit_depth_t) == sizeof(int));
static_assert(sizeof(adm_speaker_spread_mode_t) == sizeof(int));
static_assert(sizeof(adm_triple_balance_mode_t) == sizeof(int));
static_assert(sizeof(adm_binaural_spread_mode_t) == sizeof(int));
static_assert(sizeof(adm_iamf_container_t) == sizeof(int));
static_assert(sizeof(adm_apac_container_t) == sizeof(int));
static_assert(sizeof(adm_lfe_routing_mode_t) == sizeof(int));
static_assert(sizeof(adm_speaker_geometry_t) == sizeof(int));
static_assert(sizeof(adm_direct_speakers_routing_mode_t) == sizeof(int));
static_assert(sizeof(adm_log_level_t) == sizeof(int));
static_assert(sizeof(adm_render_stage_t) == sizeof(int));
static_assert(sizeof(adm_progress_operation_t) == sizeof(int));
#endif

/* ── Progress callback ───────────────────────────────────────────────────── */
/*
 * Called synchronously from within adm_render_file / adm_render_file_ex;
 * never invoked after the function returns. stage and message are valid only
 * for the callback's duration. user_data is passed through unchanged.
 */
typedef void (*adm_progress_cb)(double fraction, const char* stage, const char* message, void* user_data);

/*
 * v1.10 structured progress event for GUI integrations.
 *
 * overall_fraction is the stable whole-render progress in [0, 1].
 * stage_fraction is progress within the current stage / operation in [0, 1].
 * current_frame / total_frames are set when the operation has frame-level
 * progress; otherwise both are 0. message is valid only for the callback's
 * duration, matching adm_progress_cb. struct_size is set by the library to
 * sizeof(adm_progress_event_v2_t), allowing additive tail fields in future
 * minor versions.
 */
/* cppcheck-suppress-begin unusedStructMember */
typedef struct adm_progress_event_v2_t {
    uint32_t struct_size;
    adm_render_stage_t stage;
    adm_progress_operation_t operation;
    double overall_fraction;
    double stage_fraction;
    uint64_t current_frame;
    uint64_t total_frames;
    const char* message;
} adm_progress_event_v2_t;
/* cppcheck-suppress-end unusedStructMember */

typedef void (*adm_progress_v2_cb)(const adm_progress_event_v2_t* event, void* user_data);

/* Map a progress callback's `stage` string to adm_render_stage_t. Returns
 * ADM_STAGE_UNKNOWN for a NULL or unrecognized string. Pure, thread-safe, no
 * allocation — safe to call directly inside the progress callback. v1.7 */
adm_render_stage_t adm_render_stage_from_string(const char* stage) ADM_API_NOEXCEPT;

/* ── Runtime version query ───────────────────────────────────────────────── */
int adm_api_version_major(void) ADM_API_NOEXCEPT;
int adm_api_version_minor(void) ADM_API_NOEXCEPT;
int adm_api_version_patch(void) ADM_API_NOEXCEPT;

/* ── Context lifecycle ───────────────────────────────────────────────────── */
/*
 * adm_create_context / adm_destroy_context must be strictly paired.
 * Creation returns NULL when allocation fails.
 * A single context is not thread-safe; use one context per thread or
 * serialize access externally.
 */
adm_context_t* adm_create_context(void) ADM_API_NOEXCEPT;
void adm_destroy_context(adm_context_t* context) ADM_API_NOEXCEPT;
/*
 * Returns the latest diagnostic error message stored on this context, or an
 * empty string when none is available. The returned pointer is owned by the
 * context and remains valid until the next C API call that mutates the same
 * context, or until adm_destroy_context.
 */
const char* adm_context_last_error_message(const adm_context_t* context) ADM_API_NOEXCEPT;

/* ── v1.1 Options builder ────────────────────────────────────────────────── */
/*
 * adm_create_render_options / adm_destroy_render_options must be strictly
 * paired. Passing NULL for opts to adm_render_file_ex is equivalent to
 * passing a freshly created options object with all defaults.
 *
 * Setter return values:
 *   ADM_ERROR_OK            — value accepted.
 *   ADM_ERROR_INVALID_ARGUMENT — unrecognised enum value, or NULL layout.
 *   ADM_ERROR_INTERNAL      — memory allocation failed (string/path setters).
 * When opts is NULL all setters silently no-op and return ADM_ERROR_OK.
 */
adm_render_options_t* adm_create_render_options(void) ADM_API_NOEXCEPT;
void adm_destroy_render_options(adm_render_options_t* opts) ADM_API_NOEXCEPT;

/* Returns ADM_ERROR_INVALID_ARGUMENT for unrecognised enum values. */
adm_error_code_t adm_render_options_set_renderer(adm_render_options_t* opts, adm_renderer_t renderer) ADM_API_NOEXCEPT;

/* output_layout: "binaural" (default), "5.1", "7.1.4", "hoa3", etc. Public
 * two-channel rendering always has binaural semantics. Copied internally.
 * Returns ADM_ERROR_INVALID_ARGUMENT if layout is NULL; may return ADM_ERROR_INTERNAL on OOM. */
adm_error_code_t adm_render_options_set_output_layout(adm_render_options_t* opts, const char* layout) ADM_API_NOEXCEPT;

/* v1.28 ordinary channel-bed input. layout is "auto"/NULL/"" to auto-detect,
 * or a preset such as "5.1", "7.1.4", "22.2". Copied internally. */
adm_error_code_t adm_render_options_set_input_layout(adm_render_options_t* opts, const char* layout) ADM_API_NOEXCEPT;

/* v1.28 custom ordinary-input labels in file-channel order, comma-separated.
 * The render validates 1-64 labels, exact file-channel count, no empty/unknown/
 * duplicate labels, and the controlled catalog returned by adm_input_layouts_json.
 * NULL/"" clears the list. Mutually exclusive with an explicit input layout. */
adm_error_code_t adm_render_options_set_input_channel_labels(adm_render_options_t* opts,
                                                             const char* labels_csv) ADM_API_NOEXCEPT;

/* Returns ADM_ERROR_INVALID_ARGUMENT for unrecognised enum values. */
adm_error_code_t adm_render_options_set_output_bit_depth(adm_render_options_t* opts,
                                                         adm_output_bit_depth_t depth) ADM_API_NOEXCEPT;

/* Setting a loudness target also enables loudness normalisation (measure_loudness=true).
 * Returns ADM_ERROR_INVALID_ARGUMENT if lufs is not in [-70, 0] or is non-finite. */
adm_error_code_t adm_render_options_set_loudness_target(adm_render_options_t* opts, double lufs) ADM_API_NOEXCEPT;

/* enabled: 1 = enable peak limiting (default), 0 = disable. */
void adm_render_options_set_peak_limit(adm_render_options_t* opts, int enabled) ADM_API_NOEXCEPT;
/* Returns ADM_ERROR_INVALID_ARGUMENT if dbtp is not in [-60, 0] or is non-finite. */
adm_error_code_t adm_render_options_set_peak_limit_dbtp(adm_render_options_t* opts, double dbtp) ADM_API_NOEXCEPT;

/* enabled: 1 = raise global gain up to peak_limit_dbtp when True Peak is below ceiling. */
void adm_render_options_set_peak_normalize_to_limit(adm_render_options_t* opts, int enabled) ADM_API_NOEXCEPT;

/* Opus MKA VBR target bitrate per channel in kbps. 0 = auto; otherwise [6, 320].
 * Returns ADM_ERROR_INVALID_ARGUMENT if kbps is outside [6, 320] and not 0. */
adm_error_code_t adm_render_options_set_opus_bitrate_per_ch_kbps(adm_render_options_t* opts,
                                                                 uint32_t kbps) ADM_API_NOEXCEPT;

/* APAC total target/hint bitrate in kbps (macOS only). 0 = layout default; otherwise [64, 32768].
 * Returns ADM_ERROR_INVALID_ARGUMENT if kbps is outside [64, 32768] and not 0. */
adm_error_code_t adm_render_options_set_apac_bitrate_kbps(adm_render_options_t* opts, uint32_t kbps) ADM_API_NOEXCEPT;

/* enabled: 1 = Music DRC profile (default), 0 = None. */
void adm_render_options_set_apac_drc_music(adm_render_options_t* opts, int enabled) ADM_API_NOEXCEPT;

/* v1.27, Apple speaker output only. enabled: non-zero enables AUSpatialMixer's
 * InterAuralDelay + DistanceAttenuation rendering flags (legacy behavior); 0
 * clears both flags for ADM/SAF-style gain semantics (default). */
void adm_render_options_set_apple_speaker_rendering_flags(adm_render_options_t* opts, int enabled) ADM_API_NOEXCEPT;

/* v1.24: monitor-only. Route the multichannel monitor output through the OS spatial-audio stack for
 * system HRTF, instead of requiring a multichannel raw device. macOS: AVSampleBufferAudioRenderer (with
 * dynamic head tracking). Windows: ISpatialAudioClient (Windows Sonic / Dolby Atmos / DTS for
 * headphones; static, no OS head tracking; requires a spatial format enabled in Sound settings or
 * monitoring returns unsupported). enabled: 1 = system-spatial, 0 = raw device (default).
 * Multichannel output to a raw stereo device is rejected; headphones require binaural output.
 * Requires a supported multichannel speaker output_layout; ignored on other platforms / offline. */
void adm_render_options_set_monitor_system_spatial(adm_render_options_t* opts, int enabled) ADM_API_NOEXCEPT;

/* APAC output container. MPEG4 writes .m4a/.mp4 (default); CAF writes APAC-in-CAF
 * and requires an output path with .caf extension at render time. v1.9 */
adm_error_code_t adm_render_options_set_apac_container(adm_render_options_t* opts,
                                                       adm_apac_container_t container) ADM_API_NOEXCEPT;

/* sofa_path: user SOFA HRIR file path for binaural rendering. Room prepares SOFA natively
 * before playback; NULL or "" uses the room package binding (other binaural: built-in KEMAR).
 * May return ADM_ERROR_INTERNAL on OOM. */
adm_error_code_t adm_render_options_set_sofa_path(adm_render_options_t* opts, const char* sofa_path) ADM_API_NOEXCEPT;

/* semantic_policy_path / semantic_report_path: NULL or "" clears the field.
 * May return ADM_ERROR_INTERNAL on OOM. */
adm_error_code_t adm_render_options_set_semantic_policy_path(adm_render_options_t* opts,
                                                             const char* path) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_options_set_semantic_report_path(adm_render_options_t* opts,
                                                             const char* path) ADM_API_NOEXCEPT;

/* semantic_policy_json: an in-memory semantic-policy document (UTF-8 JSON, schema
 * "mradm.semantic-policy.v1"). When set it takes precedence over any
 * semantic_policy_path (a warning is logged if both are present), letting a GUI
 * apply an edited policy without writing a temp file. The string is copied
 * internally. NULL or "" clears the field. May return ADM_ERROR_INTERNAL on OOM.
 * Malformed JSON is not diagnosed here — it surfaces as a render error.
 * v1.5 */
adm_error_code_t adm_render_options_set_semantic_policy_json(adm_render_options_t* opts,
                                                             const char* json) ADM_API_NOEXCEPT;

/* enabled: 1 = also capture the effective semantic report in-memory, retrievable
 * after the render via adm_render_result_semantic_report_json; 0 = do not (default).
 * Independent of semantic_report_path (which writes a file copy). When opts is NULL
 * this is a safe no-op.
 * v1.5 */
void adm_render_options_set_capture_semantic_report(adm_render_options_t* opts, int enabled) ADM_API_NOEXCEPT;

/* default_interp_ms: gain-interpolation ramp when ADM block carries no interpolationLength. [0, 500].
 * Returns ADM_ERROR_INVALID_ARGUMENT if ms > 500. */
adm_error_code_t adm_render_options_set_default_interp_ms(adm_render_options_t* opts, uint32_t ms) ADM_API_NOEXCEPT;

/* object_smoothing_frames: control-rate de-zipper window in sample frames. 0 = disabled. [0, 48000].
 * Returns ADM_ERROR_INVALID_ARGUMENT if frames > 48000. */
adm_error_code_t adm_render_options_set_object_smoothing_frames(adm_render_options_t* opts,
                                                                uint32_t frames) ADM_API_NOEXCEPT;

/* Returns ADM_ERROR_INVALID_ARGUMENT for unrecognised enum values. */
adm_error_code_t adm_render_options_set_speaker_spread_mode(adm_render_options_t* opts,
                                                            adm_speaker_spread_mode_t mode) ADM_API_NOEXCEPT;
/* v1.45. Default: STANDARD. D requires Triple Balance, 48 kHz, 9.1.6 or 22.2 and offline rendering.
 * Unsupported combinations are rejected when preparing the render. NULL opts is a no-op. */
adm_error_code_t adm_render_options_set_triple_balance_mode(adm_render_options_t* opts,
                                                            adm_triple_balance_mode_t mode) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_options_set_binaural_spread_mode(adm_render_options_t* opts,
                                                             adm_binaural_spread_mode_t mode) ADM_API_NOEXCEPT;
/* v1.31. Select EAR / SAF / Triple Balance output-speaker coordinates. The Apple renderer
 * always uses its CoreAudio layout geometry. NULL opts is a safe no-op returning OK. */
adm_error_code_t adm_render_options_set_speaker_geometry(adm_render_options_t* opts,
                                                         adm_speaker_geometry_t geometry) ADM_API_NOEXCEPT;
/* v1.54: load measured directions for EAR/SAF/Triple Balance synchronously from UTF-8 JSON or a UTF-8 path.
 * NULL source selects standard. On failure the previous geometry stays active. Optional out_error
 * receives NULL or an owned diagnostic (adm_free_string). See docs/guides/CLI_USAGE.en.md. */
adm_error_code_t adm_render_options_set_speaker_geometry_json(adm_render_options_t* opts,
                                                              const char* json,
                                                              char** out_error) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_options_set_speaker_geometry_file(adm_render_options_t* opts,
                                                              const char* path,
                                                              char** out_error) ADM_API_NOEXCEPT;
/* v1.32/v1.34. Select DirectSpeakers label, position, or matrix routing. Automatic resolves to
 * label for SAF / Apple speakers and position for Apple binaural. Explicit modes
 * on unsupported backends fail when rendering. NULL opts is a safe no-op. */
adm_error_code_t
adm_render_options_set_direct_speakers_routing_mode(adm_render_options_t* opts,
                                                    adm_direct_speakers_routing_mode_t mode) ADM_API_NOEXCEPT;
/* v1.34. Matrix path / UTF-8 JSON. NULL or "" clears the field; JSON takes
 * precedence when both are set. Parsing and scene/layout validation occur at
 * render/monitor preparation time. The strings are copied internally. */
adm_error_code_t adm_render_options_set_direct_speakers_matrix_path(adm_render_options_t* opts,
                                                                    const char* path) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_options_set_direct_speakers_matrix_json(adm_render_options_t* opts,
                                                                    const char* json) ADM_API_NOEXCEPT;
/* v1.30. NULL opts is a safe no-op returning ADM_ERROR_OK. */
adm_error_code_t adm_render_options_set_lfe_routing_mode(adm_render_options_t* opts,
                                                         adm_lfe_routing_mode_t mode) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_options_set_iamf_container(adm_render_options_t* opts,
                                                       adm_iamf_container_t container) ADM_API_NOEXCEPT;
/* iamf_layers_csv: optional IAMF scalable channel layers, comma-separated
 * ("5.1,5.1.2,5.1.4,7.1.4"). NULL or "" clears the list and preserves the
 * default single-layer output_layout behavior. v1.14 */
adm_error_code_t adm_render_options_set_iamf_layers(adm_render_options_t* opts,
                                                    const char* iamf_layers_csv) ADM_API_NOEXCEPT;

/* render_start_sec / render_end_sec: output time-range trim in seconds on the
 * rendered timeline (which equals the input timeline). Loudness/True-Peak are
 * measured over the trimmed segment.
 *   start: must be finite and >= 0. Returns ADM_ERROR_INVALID_ARGUMENT otherwise.
 *   end:   sec <= 0 clears it (render to the end); a positive end must be greater
 *          than start, which is validated at render time. Non-finite returns
 *          ADM_ERROR_INVALID_ARGUMENT.
 * v1.2 */
adm_error_code_t adm_render_options_set_render_start_sec(adm_render_options_t* opts, double sec) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_options_set_render_end_sec(adm_render_options_t* opts, double sec) ADM_API_NOEXCEPT;

/* final_gain_db: unconstrained final gain in dB, applied after all automatic gain
 * staging (loudness / peak). It bypasses peak limiting and may push the signal
 * above the peak ceiling and above 0 dBFS (integer outputs can clip); it is
 * reflected in the reported metrics and file metadata. 0 = no-op. No range limit;
 * a non-finite value returns ADM_ERROR_INVALID_ARGUMENT.
 * v1.3 */
adm_error_code_t adm_render_options_set_final_gain_db(adm_render_options_t* opts, double db) ADM_API_NOEXCEPT;

/* ── v1.4 Cancellation ───────────────────────────────────────────────────── */
/*
 * Cooperative cancellation for a running render. Typical use: the GUI creates one
 * token, passes it to the render options, starts adm_render_file_ex on a worker
 * thread, and calls adm_cancel from the UI thread when the user clicks "Cancel".
 * The active render then aborts at the next internal chunk/stage boundary and
 * returns ADM_ERROR_CANCELLED; any partially written output file is removed.
 *
 * adm_create_cancel_token / adm_destroy_cancel_token must be strictly paired.
 * The token may be reused across renders: call adm_reset_cancel_token between
 * renders to clear a prior cancellation. A token must outlive every render whose
 * options reference it (it is borrowed, not owned, by the options object).
 *
 * THREAD SAFETY: unlike adm_context_t, a cancel token is explicitly safe to use
 * from a thread other than the one running the render — adm_cancel may be called
 * concurrently with an in-flight adm_render_file_ex that references the token.
 * adm_create / adm_reset / adm_destroy are NOT thread-safe relative to a render
 * in progress and must not race with it (reset/destroy only once the render has
 * returned). adm_cancel is idempotent.
 */
adm_cancel_token_t* adm_create_cancel_token(void) ADM_API_NOEXCEPT;
void adm_destroy_cancel_token(adm_cancel_token_t* token) ADM_API_NOEXCEPT;

/* Request cancellation. Idempotent; thread-safe relative to a running render.
 * Passing NULL is a safe no-op. */
void adm_cancel(adm_cancel_token_t* token) ADM_API_NOEXCEPT;

/* Clear a prior cancellation so the token can drive a fresh render. Must not race
 * with a render in progress. Passing NULL is a safe no-op. */
void adm_reset_cancel_token(adm_cancel_token_t* token) ADM_API_NOEXCEPT;

/* Associate a cancel token with these render options. The token is borrowed and
 * must outlive any render using these options. Passing token == NULL clears the
 * association (the render becomes non-cancellable). When opts is NULL this is a
 * safe no-op. */
void adm_render_options_set_cancel_token(adm_render_options_t* opts, adm_cancel_token_t* token) ADM_API_NOEXCEPT;

/* ── Render ──────────────────────────────────────────────────────────────── */
/*
 * adm_render_file — v1.0 entry point, preserved for binary compatibility.
 * Equivalent to adm_render_file_ex with opts == NULL (all defaults).
 * output_path may be NULL to derive a path automatically.
 * progress may be NULL. result may be NULL to suppress result allocation.
 */
adm_error_code_t adm_render_file(adm_context_t* context,
                                 const char* input_path,
                                 const char* output_path,
                                 adm_progress_cb progress,
                                 void* user_data,
                                 adm_render_result_t** result) ADM_API_NOEXCEPT;

/*
 * adm_render_file_ex — v1.1 entry point with full options support.
 * opts may be NULL (equivalent to all defaults).
 * All other parameters behave identically to adm_render_file.
 */
adm_error_code_t adm_render_file_ex(adm_context_t* context,
                                    const char* input_path,
                                    const char* output_path,
                                    const adm_render_options_t* opts,
                                    adm_progress_cb progress,
                                    void* user_data,
                                    adm_render_result_t** result) ADM_API_NOEXCEPT;

/*
 * adm_render_file_ex2 — v1.10 entry point with structured progress events.
 * All parameters behave like adm_render_file_ex, except progress uses
 * adm_progress_v2_cb. opts may be NULL (equivalent to all defaults).
 */
adm_error_code_t adm_render_file_ex2(adm_context_t* context,
                                     const char* input_path,
                                     const char* output_path,
                                     const adm_render_options_t* opts,
                                     adm_progress_v2_cb progress,
                                     void* user_data,
                                     adm_render_result_t** result) ADM_API_NOEXCEPT;

/* ── Result lifecycle ────────────────────────────────────────────────────── */
/*
 * Call adm_destroy_render_result for every non-NULL result handle.
 * All const char* values returned by result accessors are owned by the
 * result handle and remain valid until adm_destroy_render_result is called.
 */
void adm_destroy_render_result(adm_render_result_t* result) ADM_API_NOEXCEPT;
adm_error_code_t adm_render_result_error_code(const adm_render_result_t* result) ADM_API_NOEXCEPT;
const char* adm_render_result_message(const adm_render_result_t* result) ADM_API_NOEXCEPT;

/* v1.1 result accessors */

/* Returns the actual output file path written (including auto-derived paths). NULL if result is NULL. */
const char* adm_render_result_output_path(const adm_render_result_t* result) ADM_API_NOEXCEPT;

/*
 * adm_render_result_loudness_lufs / adm_render_result_peak_dbtp:
 * Returns 1 and writes the value to *out_value if the metric is present.
 * Returns 0 if the metric is absent (silence, signal too short for gating,
 * or loudness measurement was not requested). out_value may be NULL.
 */
int adm_render_result_loudness_lufs(const adm_render_result_t* result, double* out_value) ADM_API_NOEXCEPT;
int adm_render_result_peak_dbtp(const adm_render_result_t* result, double* out_value) ADM_API_NOEXCEPT;

/*
 * adm_render_result_semantic_report_json (v1.5): the effective semantic-policy
 * report (UTF-8 JSON, schema "mradm.semantic-report.v1") captured during the
 * render, if the request enabled it via adm_render_options_set_capture_semantic_report.
 * Returns NULL if not captured (flag off) or if result is NULL. The string is owned
 * by the result handle and remains valid until adm_destroy_render_result (do NOT
 * pass it to adm_free_string). Available regardless of the render's error code, so a
 * GUI can show the report even when a later stage failed.
 */
const char* adm_render_result_semantic_report_json(const adm_render_result_t* result) ADM_API_NOEXCEPT;

/*
 * Diagnostic log captured during the render that produced `result`.
 * These are the warning/info/debug lines emitted by the engine and renderer
 * backends (importer warnings, semantic-policy rewrites, backend identity,
 * measured loudness/peak, gain adjustments, encoding steps). Use them to drive
 * a log panel or surface non-fatal warnings to the user.
 *
 * NOTE: the terminal failure reason is always available via
 * adm_render_result_message() / adm_render_result_error_code(), even on early
 * errors that abort before any log line is emitted. An empty log does NOT imply
 * the render succeeded — always check the error code.
 */

/* Number of captured log entries. Returns 0 if result is NULL. In the
 * (practically unreachable) event of more than UINT32_MAX entries, the count is
 * saturated at UINT32_MAX rather than truncated. */
uint32_t adm_render_result_log_count(const adm_render_result_t* result) ADM_API_NOEXCEPT;

/*
 * Read the log entry at `index` (0-based, < adm_render_result_log_count).
 * Returns 1 and writes the requested fields if index is valid; returns 0 if
 * result is NULL or index is out of range. Any out pointer may be NULL.
 * The strings written to *out_module / *out_message are owned by the result
 * handle and remain valid until adm_destroy_render_result.
 */
int adm_render_result_log_entry(const adm_render_result_t* result,
                                uint32_t index,
                                adm_log_level_t* out_level,
                                const char** out_module,
                                const char** out_message) ADM_API_NOEXCEPT;

/* ── v1.1 Probe ──────────────────────────────────────────────────────────── */
/*
 * adm_probe_file: quickly import ADM scene metadata without rendering.
 * Returns ADM_ERROR_OK and writes a handle to *out on success.
 * The caller must release the handle with adm_destroy_scene_info.
 * out may be NULL to just validate the file without allocating a handle.
 */
adm_error_code_t
adm_probe_file(adm_context_t* context, const char* input_path, adm_scene_info_t** out) ADM_API_NOEXCEPT;

void adm_destroy_scene_info(adm_scene_info_t* info) ADM_API_NOEXCEPT;

uint32_t adm_scene_info_sample_rate(const adm_scene_info_t* info) ADM_API_NOEXCEPT;
uint32_t adm_scene_info_channels(const adm_scene_info_t* info) ADM_API_NOEXCEPT;
uint64_t adm_scene_info_frames(const adm_scene_info_t* info) ADM_API_NOEXCEPT;
double adm_scene_info_duration_seconds(const adm_scene_info_t* info) ADM_API_NOEXCEPT;
uint32_t adm_scene_info_programme_count(const adm_scene_info_t* info) ADM_API_NOEXCEPT;
uint32_t adm_scene_info_object_count(const adm_scene_info_t* info) ADM_API_NOEXCEPT;

/* ── v1.1 Scene inspect (JSON) ───────────────────────────────────────────── */
/*
 * adm_inspect_file_json: import the full ADM scene and serialize it to a JSON
 * string (UTF-8). The JSON mirrors the `mradm inspect` field set: file info,
 * programmes, contents, objects (with per-track / per-block detail), HOA tracks,
 * and import warnings. Optional fields are omitted when unset.
 *
 * The root object carries a stable schema identity for version detection:
 *   "schema": "mradm.scene-inspect", "schema_version": 1
 * schema_version is bumped only on a breaking change to the field set;
 * additive fields keep version 1.
 *
 * On success returns ADM_ERROR_OK and, if out_json is non-NULL, writes a
 * heap-allocated NUL-terminated string to *out_json. That string is owned by
 * the CALLER and must be released with adm_free_string (never free()/delete).
 * out_json may be NULL to just validate that the file parses, allocating nothing.
 * Returns ADM_ERROR_INVALID_ARGUMENT for a NULL/empty input or context, and the
 * mapped error (e.g. ADM_ERROR_IO) if the file is missing or not valid ADM.
 */
adm_error_code_t
adm_inspect_file_json(adm_context_t* context, const char* input_path, char** out_json) ADM_API_NOEXCEPT;

/*
 * adm_inspect_file_xml: return the raw <axml> chunk (ADM XML) embedded in the
 * BWF file, verbatim (UTF-8). Mirrors `mradm inspect --xml`.
 *
 * On success returns ADM_ERROR_OK and, if out_xml is non-NULL, writes a
 * heap-allocated NUL-terminated string to *out_xml, owned by the CALLER and
 * released with adm_free_string (never free()/delete). out_xml may be NULL to
 * just validate that the chunk can be read, allocating nothing. Returns
 * ADM_ERROR_INVALID_ARGUMENT for a NULL/empty input or context, and the mapped
 * error (e.g. ADM_ERROR_IO) if the file is missing, invalid, or has no axml.
 */
adm_error_code_t adm_inspect_file_xml(adm_context_t* context, const char* input_path, char** out_xml) ADM_API_NOEXCEPT;

/*
 * adm_policy_template_json: build the editable neutral semantic-policy template
 * for the scene as a JSON string (UTF-8). Mirrors
 * `mradm inspect --write-semantic-policy-template` but returns the template
 * in-memory instead of writing a file — a GUI can present/edit it, then feed the
 * edited file back via adm_render_options_set_semantic_policy_path. The result is
 * a valid policy document (root carries "schema": "mradm.semantic-policy.v1").
 *
 * On success returns ADM_ERROR_OK and, if out_json is non-NULL, writes a
 * heap-allocated NUL-terminated string to *out_json, owned by the CALLER and
 * released with adm_free_string. out_json may be NULL to just validate the file.
 * Returns ADM_ERROR_INVALID_ARGUMENT for NULL/empty input or context, and the
 * mapped error (e.g. ADM_ERROR_IO) if the file is missing or not valid ADM.
 */
adm_error_code_t
adm_policy_template_json(adm_context_t* context, const char* input_path, char** out_json) ADM_API_NOEXCEPT;

/* ── v1.13 Semantic write-back (export) ──────────────────────────────────── */
/*
 * adm_export_file: apply the semantic policy carried by opts (in-memory JSON
 * preferred over file path) and write a new ADM BWF at output_path, reusing the
 * source file's PCM and chna chunk byte-for-byte (chunk-level RIFF/BW64 rewrite,
 * no sample decode — bit-exact audio) — only the ADM metadata (axml) is rewritten
 * with the policy-applied values. Pass opts == NULL (or opts with no
 * policy set) for a plain ADM round-trip. Mirrors the `mradm export` subcommand.
 *
 * Stage 1 writes back Objects (object gain/mute; block gain/diffuse/extent/
 * divergence/channelLock/jumpPosition/interpolationLength) and DirectSpeakers
 * gain. Position and HOA pack gain/mute are not written back yet.
 *
 * Returns ADM_ERROR_OK on success, ADM_ERROR_INVALID_ARGUMENT for a NULL/empty
 * context/input/output, and the mapped error (e.g. ADM_ERROR_IO,
 * ADM_ERROR_UNSUPPORTED) on failure.
 */
adm_error_code_t adm_export_file(adm_context_t* context,
                                 const char* input_path,
                                 const char* output_path,
                                 const adm_render_options_t* opts) ADM_API_NOEXCEPT;

/* Release a heap string returned by adm_inspect_file_json (and any future ABI
 * function documented as returning an owned string). Passing NULL is a safe no-op. */
void adm_free_string(char* s) ADM_API_NOEXCEPT;

/* ── v1.1 Capabilities (JSON) ────────────────────────────────────────────── */
/*
 * adm_capabilities_json: enumerate the available renderer backends and their
 * capabilities as a JSON string (UTF-8). Mirrors the `mradm backends` field set:
 * each backend carries its feature flags (objects / direct_speakers / hoa /
 * channel_lock / object_divergence / screen_ref / diffuse) and a list of
 * supported output layouts. Each backend's "renderer" field is the string a
 * caller passes to adm_render_options_set_renderer ("ear"/"saf"/"hoa"/"saf-binaural").
 *
 * The root object carries a stable schema identity for version detection:
 *   "schema": "mradm.capabilities", "schema_version": 1
 *
 * On success returns ADM_ERROR_OK and writes a heap string to *out_json, owned
 * by the CALLER and released with adm_free_string (never free()/delete).
 * out_json must be non-NULL (returns ADM_ERROR_INVALID_ARGUMENT otherwise),
 * as is context.
 */
adm_error_code_t adm_capabilities_json(adm_context_t* context, char** out_json) ADM_API_NOEXCEPT;

/* ── v1.1 Layouts (JSON) ─────────────────────────────────────────────────── */
/*
 * adm_layouts_json: the output channel-order reference as a JSON string (UTF-8).
 * Mirrors the `mradm layouts` field set: for each container format + layout, the
 * channel count, container mapping description, final channel order, an optional
 * note, and "supported_by" (which renderer backends support that layout —
 * a subset of "ear"/"saf"/"hoa"/"saf-binaural").
 *
 * The root object carries a stable schema identity for version detection:
 *   "schema": "mradm.layouts", "schema_version": 1
 *
 * On success returns ADM_ERROR_OK and writes a heap string to *out_json, owned
 * by the CALLER and released with adm_free_string (never free()/delete).
 * out_json must be non-NULL (returns ADM_ERROR_INVALID_ARGUMENT otherwise),
 * as is context.
 */
adm_error_code_t adm_layouts_json(adm_context_t* context, char** out_json) ADM_API_NOEXCEPT;

/* v1.28: ordinary input presets, custom label catalog, aliases, WAVE masks,
 * and nominal geometry. Schema: "mradm.input-layouts", version 1. */
adm_error_code_t adm_input_layouts_json(adm_context_t* context, char** out_json) ADM_API_NOEXCEPT;

/* ── v1.6 Output formats (JSON) ──────────────────────────────────────────── */
/*
 * adm_output_formats_json: the output container-format reference as a JSON string
 * (UTF-8). For each output container the engine can produce, reports its file
 * extensions, whether it is "available" in this build / on this platform (with a
 * human-readable "available_reason" when not), and its constraints: "lossy",
 * "max_channels" (0 = unlimited), "fixed_sample_rate" (0 = any), "supports_height",
 * optional "bit_depths", and a bitrate range ("bitrate_kbps_per_ch" for Opus or
 * "bitrate_kbps_total" for APAC, each {min, max, auto:0}). The root also carries a
 * "features" object of build/platform flags: "apac", "iamf", "iamf_mp4_packager",
 * "sofa", "hptf". A GUI uses this to gray out unavailable formats and validate inputs,
 * rather than hard-coding the platform/build matrix.
 *
 * The root object carries a stable schema identity for version detection:
 *   "schema": "mradm.output-formats", "schema_version": 1
 *
 * On success returns ADM_ERROR_OK and writes a heap string to *out_json, owned by
 * the CALLER and released with adm_free_string (never free()/delete). out_json
 * must be non-NULL (returns ADM_ERROR_INVALID_ARGUMENT otherwise), as is context.
 *
 * Does no project-file I/O. NOTE: in IAMF-enabled builds, computing the
 * "iamf_mp4_packager" flag probes PATH for an MP4 packager and may briefly spawn a
 * short-lived `mp4box`/`ffmpeg -version` subprocess; in the default build
 * (MR_ADM_ENABLE_IAMF=OFF) that flag is false and no probe runs. If you call this
 * on a hot path, cache the result rather than re-querying.
 */
adm_error_code_t adm_output_formats_json(adm_context_t* context, char** out_json) ADM_API_NOEXCEPT;

/* ── v1.12 Render support matrix (JSON) ─────────────────────────────────── */
/*
 * adm_render_support_matrix_json: concrete renderer × layout × output-target
 * support matrix as a JSON string (UTF-8). This combines the renderer
 * capabilities, layout/channel-order table, and output format/container
 * constraints into entries with:
 *
 *   renderer, layout, layout_id, channels, is_3d,
 *   target, format, container, encoding, supported, optional reason
 *
 * Targets distinguish containers/options that share an extension or codec, e.g.
 * "caf" (PCM CAF) versus "apac_caf", and "iamf" versus "iamf_mp4".
 *
 * The root object carries:
 *   "schema": "mradm.render-support-matrix", "schema_version": 1
 *
 * On success returns ADM_ERROR_OK and writes a heap string to *out_json, owned by
 * the CALLER and released with adm_free_string (never free()/delete). out_json
 * must be non-NULL (returns ADM_ERROR_INVALID_ARGUMENT otherwise), as is context.
 *
 * Does no project-file I/O. Like adm_output_formats_json, IAMF-enabled builds may
 * probe PATH for an MP4 packager while computing the IAMF MP4 availability flag.
 */
adm_error_code_t adm_render_support_matrix_json(adm_context_t* context, char** out_json) ADM_API_NOEXCEPT;

/* ── v1.8 Preview session ────────────────────────────────────────────────── */
/*
 * A reusable preview / scrubbing session. adm_create_preview_session imports the ADM
 * scene and applies the semantic policy from `opts` ONCE; adm_preview_render_window
 * then renders arbitrary output sub-windows of that same (input, options) cheaply by
 * reusing the cached scene (skipping re-import + policy) together with on-demand
 * window rendering. Intended for GUI timeline scrubbing.
 *
 * adm_create_preview_session / adm_destroy_preview_session must be strictly paired.
 * A session is NOT thread-safe; use one per thread or serialize access. The cancel
 * token referenced by `opts` (if any) is captured at creation and applies to every
 * window render. opts may be NULL (all defaults). The render trim fields of opts
 * (set_render_start_sec / set_render_end_sec) are IGNORED — the window is supplied
 * per call to adm_preview_render_window.
 *
 * Returns ADM_ERROR_INVALID_ARGUMENT for NULL context/input/out, the mapped import
 * error (e.g. ADM_ERROR_IO) for a missing/invalid file, or a semantic-policy error.
 * On success writes a session handle to *out.
 */
adm_error_code_t adm_create_preview_session(adm_context_t* context,
                                            const char* input_path,
                                            const adm_render_options_t* opts,
                                            adm_preview_session_t** out) ADM_API_NOEXCEPT;

void adm_destroy_preview_session(adm_preview_session_t* session) ADM_API_NOEXCEPT;

/*
 * Render the output window [start_sec, end_sec) of the session's cached scene to
 * output_path. start_sec must be finite and >= 0. end_sec <= 0 means "to the end"
 * (no tail trim); a positive end_sec must be greater than start_sec (validated at
 * render time). output_path may be NULL to derive a path automatically. progress and
 * result behave as in adm_render_file_ex (result may be NULL). The chosen backend
 * renders only the window when it supports on-demand windowing; the reported
 * loudness / True-Peak describe the window.
 *
 * RESULT ACCESSORS: adm_render_result_output_path / _loudness_lufs / _peak_dbtp and
 * the log accessors work as usual. The semantic report is NOT one of them here: it is
 * built once at session creation from the session's options and is NOT regenerated per
 * window, so adm_render_result_semantic_report_json() on a preview result is always
 * NULL regardless of the opts' capture_semantic_report flag. To inspect the effective
 * policy, render once via adm_render_file_ex with capture enabled (or use
 * adm_inspect_file_json) before/outside the preview loop.
 *
 * Returns ADM_ERROR_INVALID_ARGUMENT for a NULL session or out-of-range start/end.
 */
adm_error_code_t adm_preview_render_window(adm_preview_session_t* session,
                                           double start_sec,
                                           double end_sec,
                                           const char* output_path,
                                           adm_progress_cb progress,
                                           void* user_data,
                                           adm_render_result_t** result) ADM_API_NOEXCEPT;

/* v1.10 structured-progress equivalent of adm_preview_render_window. */
adm_error_code_t adm_preview_render_window_v2(adm_preview_session_t* session,
                                              double start_sec,
                                              double end_sec,
                                              const char* output_path,
                                              adm_progress_v2_cb progress,
                                              void* user_data,
                                              adm_render_result_t** result) ADM_API_NOEXCEPT;

/* ── Standalone PoseBridge head tracking (current protocol 3) ──────────────
 * The unshipped head-tracking draft has been replaced as a unit. Check ABI
 * version >=1.42 and compile against this header. Other audio APIs are unchanged.
 * Loopback-only UDP. No control commands, GUI, audio callback, or device writes.
 * Serialize handle calls; destroy must not overlap any access. Poll on a control
 * thread and apply host recenter/smoothing/arbitration before listener setters.
 */
typedef struct adm_osc_head_tracking_t adm_osc_head_tracking_t;
typedef enum adm_osc_head_tracking_state_t {
    ADM_OSC_HEAD_TRACKING_IDLE = 0,
    ADM_OSC_HEAD_TRACKING_WAITING = 1,
    ADM_OSC_HEAD_TRACKING_ACTIVE = 2,
    ADM_OSC_HEAD_TRACKING_STALE = 3,
    ADM_OSC_HEAD_TRACKING_STOPPED = 4,
    ADM_OSC_HEAD_TRACKING_FAILED = 5
} adm_osc_head_tracking_state_t;

typedef struct adm_osc_head_tracking_config_t {
    uint32_t struct_size;
    uint32_t listen_port;  /* 0 = ephemeral; NULL config defaults to 9000 */
    const char* source_id; /* optional UTF-8 filter, copied on create; 1..256 bytes */
} adm_osc_head_tracking_config_t;

typedef struct adm_head_tracking_pose_t {
    uint32_t struct_size;
    uint32_t protocol_version;
    uint32_t has_pose;
    uint32_t fresh; /* false after >=500 ms including source host holding time, or a confirmed source stop */
    uint64_t receiver_session_id;
    uint64_t receiver_sequence;
    uint64_t receiver_received_ns;
    uint64_t age_ms; /* receiver time since receiving the last accepted pose */
    uint64_t instance_id;
    uint64_t source_session_id;
    uint64_t source_sequence;
    uint64_t tx_sequence;
    uint64_t reference_epoch;
    uint64_t metadata_revision;
    uint64_t source_received_ns;
    uint64_t source_age_at_send_ns; /* PoseBridge host holding time; NOT end-to-end sample age */
    uint64_t sample_time_ms;
    uint64_t sample_clock_epoch;
    uint32_t sample_time_kind; /* 0 absent, 1 unsynchronized device calendar since 2000, 2 synthetic elapsed */
    float quaternion_xyzw[4];  /* Hamilton q_y(yaw)*q_x(pitch)*q_z(roll), NOT scene-space axes */
    float yaw_deg;             /* left positive */
    float pitch_deg;           /* up positive */
    float roll_deg;            /* right tilt positive */
} adm_head_tracking_pose_t;

typedef struct adm_osc_head_tracking_status_t {
    uint32_t struct_size;
    int32_t state;
    uint32_t bound_port;
    uint32_t has_pose;
    uint64_t session_id;
    uint64_t sequence;
    uint64_t packets_received;
    uint64_t rejected_packets;
    uint64_t recovery_count;
    uint64_t age_ms;
    uint64_t pose_packets;
    uint64_t telemetry_packets;
    uint64_t ignored_sources;
    uint64_t protocol_mismatches;
    uint64_t missing_tx_packets; /* transmitter sequence gaps, excluding intentional sample coalescing */
    uint32_t has_heartbeat;
    uint32_t heartbeat_alive; /* independent 3-second TTL; never refreshes pose freshness */
    uint64_t heartbeat_age_ms;
} adm_osc_head_tracking_status_t;

/* Empty filter binds the first valid pose source. Only a new start clears binding.
 * One complete pose per datagram; no bundles. All 64-bit times retain distinct
 * clock domains. No-data/stale are snapshots, not errors; unknown output tails
 * are untouched, undersized structs rejected. Stop joins and releases the port.
 */
adm_error_code_t adm_create_osc_head_tracking(const adm_osc_head_tracking_config_t* config,
                                              adm_osc_head_tracking_t** out) ADM_API_NOEXCEPT;
void adm_destroy_osc_head_tracking(adm_osc_head_tracking_t* receiver) ADM_API_NOEXCEPT;
adm_error_code_t adm_osc_head_tracking_start(adm_osc_head_tracking_t* receiver) ADM_API_NOEXCEPT;
void adm_osc_head_tracking_stop(adm_osc_head_tracking_t* receiver) ADM_API_NOEXCEPT;
adm_error_code_t adm_osc_head_tracking_get_pose(const adm_osc_head_tracking_t* receiver,
                                                adm_head_tracking_pose_t* out) ADM_API_NOEXCEPT;
adm_error_code_t adm_osc_head_tracking_get_status(const adm_osc_head_tracking_t* receiver,
                                                  adm_osc_head_tracking_status_t* out) ADM_API_NOEXCEPT;
/* Atomic pose/source/telemetry snapshot; decimal strings represent 64-bit values.
 * *out_json is NULL on failure. Release success output using adm_free_string. */
adm_error_code_t adm_osc_head_tracking_snapshot_json(const adm_osc_head_tracking_t* receiver,
                                                     char** out_json) ADM_API_NOEXCEPT;
/* Receiver-owned copy until next error query or destruction. Includes protocol mismatch diagnostics. */
const char* adm_osc_head_tracking_last_error_message(adm_osc_head_tracking_t* receiver) ADM_API_NOEXCEPT;

/* ── v1.15 Realtime monitor ───────────────────────────────────────────────── */
/*
 * A persistent realtime monitor: streams the rendered ADM scene to the default audio output
 * device while play / pause / seek / loop control playback. Status, levels and the
 * diagnostics log are POLLED (no callbacks into the caller — see the realtime monitoring
 * design). A monitor is NOT thread-safe; serialize calls or use one per thread.
 *
 * adm_create_monitor imports the scene + applies the semantic policy from `opts`, resolves
 * the backend, and starts the default output device. `opts` may be NULL (all defaults).
 * Backends that require 48 kHz (binaural) reject other input rates. Returns the import /
 * policy / backend error, ADM_ERROR_UNSUPPORTED when the backend has no realtime stream, or
 * ADM_ERROR_INTERNAL when no audio output device is available. create / destroy must pair.
 */
typedef struct adm_monitor_t adm_monitor_t; /* v1.15 */

adm_error_code_t adm_create_monitor(adm_context_t* context,
                                    const char* input_path,
                                    const adm_render_options_t* opts,
                                    adm_monitor_t** out) ADM_API_NOEXCEPT;

/*
 * v1.21: enumerate the system's audio output devices as a JSON array, e.g.
 *   [{"id":"<token>","name":"Built-in Output","default":true}, ...]
 * `id` is an opaque token to pass to adm_create_monitor_ex / adm_monitor_set_output_device
 * (empty list = enumeration unavailable; callers fall back to the default device). On success
 * *out_json is owned by the CALLER and released with adm_free_string (never free()/delete).
 */
adm_error_code_t adm_monitor_output_devices_json(adm_context_t* context, char** out_json) ADM_API_NOEXCEPT;

/*
 * v1.21: like adm_create_monitor, but opens the output device identified by `device_id`
 * (a token from adm_monitor_output_devices_json). device_id == NULL or "" opens the system
 * default device — i.e. adm_create_monitor(ctx, path, opts, out) is exactly
 * adm_create_monitor_ex(ctx, path, opts, NULL, out). An unresolvable token falls back to the
 * default device.
 */
adm_error_code_t adm_create_monitor_ex(adm_context_t* context,
                                       const char* input_path,
                                       const adm_render_options_t* opts,
                                       const char* device_id,
                                       adm_monitor_t** out) ADM_API_NOEXCEPT;
void adm_destroy_monitor(adm_monitor_t* monitor) ADM_API_NOEXCEPT;
/*
 * v1.26: Returns the latest diagnostic error message stored on this monitor,
 * or an empty string when none is available. The returned pointer is owned by
 * the monitor and remains valid until the next adm_monitor_* call that mutates
 * the same monitor, or until adm_destroy_monitor.
 */
const char* adm_monitor_last_error_message(const adm_monitor_t* monitor) ADM_API_NOEXCEPT;

adm_error_code_t adm_monitor_play(adm_monitor_t* monitor) ADM_API_NOEXCEPT;
adm_error_code_t adm_monitor_pause(adm_monitor_t* monitor) ADM_API_NOEXCEPT;
adm_error_code_t adm_monitor_seek(adm_monitor_t* monitor, double seconds) ADM_API_NOEXCEPT;
/* end_seconds <= start_seconds disables looping. */
adm_error_code_t
adm_monitor_set_loop(adm_monitor_t* monitor, double start_seconds, double end_seconds) ADM_API_NOEXCEPT;

/*
 * v1.16: a single object's live monitoring override. gain_db is additive on top of the
 * object's baked gain; monitoring renderers move to each target with a short sample-domain
 * ramp. The *_scale fields are the realtime subset of the semantic policy's topology controls
 * (multiplicative, 1.0 = no change). SAF binaural coalesces their targets, rebuilds the source
 * graph with its prepared HRTF data, and crossfades the outgoing/incoming DSP states. object_id
 * matches the scene's ADM audioObject id. Set struct_size = sizeof(adm_monitor_override_t) on every element; the
 * library reads array elements using that as the stride, so fields may be appended in a
 * later minor version without breaking callers built against this header.
 */
typedef struct adm_monitor_override_t {
    uint32_t struct_size;
    const char* object_id;
    float gain_db;
    float diffuse_scale;
    float extent_scale; /* legacy/common multiplier for width/height/depth */
    float divergence_scale;
    float extent_width_scale;  /* v1.19: additional width multiplier; default 1.0 when absent */
    float extent_height_scale; /* v1.19: additional height multiplier; default 1.0 when absent */
    float extent_depth_scale;  /* v1.19: additional depth multiplier; default 1.0 when absent */
    /* v1.20: optional DirectSpeakers channel filter. When non-NULL and non-empty, this override
       applies only to the bed channel whose speaker label matches (case/separator-insensitive),
       so one bed (one audioObject, many channels) can be gained per channel. NULL/"" = the whole
       object (default). Mirrors the export semantic-policy DirectSpeakers speaker_label filter. */
    const char* speaker_label;
    /* v1.23: head-tracking participation. 0 (default) = world-locked (fixed in the world, counter-
       rotates as the listener turns their head — current behavior). Non-zero = head-locked (stays
       fixed relative to the head; head tracking does NOT move it, e.g. narration / music). Resolved
       per channel like gain (whole-object vs speaker_label). The Apple monitor backend (per-bus
       head-orientation compensation) and the SAF binaural backend honor it; others ignore it.
       struct_size guards legacy. */
    int32_t head_locked;
    /* v1.29: size guard occupying the old 64-bit ABI's tail padding. Set to 0. This keeps the
       following mute field beyond sizeof(adm_monitor_override_t) as seen by v1.23-v1.28 callers. */
    uint32_t reserved_v1_29;
    /* v1.29: non-zero = exact mute for this object/channel. gain_db is ignored while muted.
       Missing from an older caller's struct_size = 0 (unmuted). */
    int32_t mute;
    /* v1.33: size guard occupying the v1.29-v1.32 64-bit ABI's tail padding. Set to 0. */
    uint32_t reserved_v1_33;
    /* v1.33: 0 = inherit the active ADM block's effective headLocked; non-zero = explicitly
       override it with head_locked. Callers whose struct_size does not cover this field retain
       the v1.23 behavior where head_locked is always explicit. */
    int32_t head_locked_valid;
} adm_monitor_override_t;

/*
 * Replace the full set of live overrides (objects not listed render at their prepared
 * values). `overrides` may be NULL when count == 0 to clear all overrides. Each element's
 * struct_size must cover at least through divergence_scale; the first element's struct_size
 * is the array stride. Non-finite gain_db / *_scale values and unmuted gains whose
 * float linear value overflows are rejected with ADM_ERROR_INVALID_ARGUMENT before
 * publication, preserving the previous overrides and revision. `revision` is echoed back through
 * adm_monitor_status_t.override_revision once the worker applies the snapshot, so a UI can
 * confirm its edit landed without a callback.
 */
adm_error_code_t adm_monitor_set_overrides(adm_monitor_t* monitor,
                                           const adm_monitor_override_t* overrides,
                                           uint32_t count,
                                           uint64_t revision) ADM_API_NOEXCEPT;

/*
 * v1.22: set the live listener head orientation (head tracking / manual free-look) in degrees.
 * yaw is +left (matching ADM azimuth), pitch +up, roll follows the unit's sign. The Apple
 * binaural backend (HeadYaw/Pitch/Roll global AU params) and the SAF binaural backend (per-source
 * HRTF direction rotation) apply it; other backends accept but ignore it. Takes effect at the next
 * worker block boundary and survives a backend / output-device switch. Non-finite values return
 * ADM_ERROR_INVALID_ARGUMENT.
 */
adm_error_code_t adm_monitor_set_listener_orientation(adm_monitor_t* monitor,
                                                      float yaw_deg,
                                                      float pitch_deg,
                                                      float roll_deg) ADM_API_NOEXCEPT;

/*
 * v1.17: hot-switch the rendering backend / layout live, reusing the already-imported +
 * policy-applied scene. `opts` selects the new renderer + output layout (other fields as in
 * adm_render_options); NULL uses defaults. The new backend is prepared off the audio thread
 * and crossfaded in. The new stream must keep the current monitor sample rate and channel count.
 * A channel-count change returns ADM_ERROR_UNSUPPORTED and preserves the current stream.
 * Speaker and HOA output is never downmixed to stereo. Returns the resolve / prepare error otherwise.
 */
adm_error_code_t adm_monitor_switch_backend(adm_monitor_t* monitor, const adm_render_options_t* opts) ADM_API_NOEXCEPT;

/* ── v1.37: HpTF 耳机补偿 ──────────────────────────────────────────────────── */

typedef enum adm_hptf_preamp_mode_t {
    /* 严格使用文件里的 Preamp 值；合成响应仍 > 0 dB 时只在日志里告警，不改用户数值。 */
    ADM_HPTF_PREAMP_WARN_ONLY = 0,
    /* 按可听频段幅度响应的保守上界增加衰减；瞬态峰值仍由输出保护器处理。 */
    ADM_HPTF_PREAMP_AUTO_TRIM = 1
} adm_hptf_preamp_mode_t;

#ifdef __cplusplus
static_assert(sizeof(adm_hptf_preamp_mode_t) == sizeof(int));
#endif

/* AutoEq ParametricEQ profile 与 Preamp 策略。两条实时路径共用。
 * profile_path 为 NULL 或 "" 表示关闭补偿（精确直通）。
 * 老调用方的 struct_size 若不含 preamp_mode，按 ADM_HPTF_PREAMP_WARN_ONLY 处理。 */
typedef struct adm_hptf_config_t {
    uint32_t struct_size;
    const char* profile_path;
    int32_t preamp_mode;     /* adm_hptf_preamp_mode_t */
    uint32_t reserved_v1_37; /* 置 0；占住 64 位对齐的尾部填充 */
    uint64_t revision;       /* 回调应用后经 adm_hptf_info_t.applied_revision 回显 */
} adm_hptf_config_t;

/* 当前生效的补偿状态。Set struct_size = sizeof(adm_hptf_info_t) 后调用。 */
typedef struct adm_hptf_info_t {
    uint32_t struct_size;
    int32_t enabled;           /* 0 = 零滤波器且单位前级增益的 bypass */
    uint32_t band_count;       /* 实际进入级联的双二阶段数 */
    uint32_t sample_rate;      /* 系数所针对的采样率 */
    float preamp_db;           /* 文件里的 Preamp 值 */
    float auto_trim_db;        /* 额外压低量；warn_only 下恒为 0 */
    float max_response_db;     /* 20 Hz–20 kHz 峰值（含 preamp）；> 0 表示可能削波 */
    uint32_t reserved_v1_37;   /* 置 0 */
    uint64_t applied_revision; /* 音频回调已取用的 revision */
} adm_hptf_info_t;

/*
 * v1.37: 实时加载 / 切换 / 关闭耳机补偿。文件解析与系数设计在调用线程同步完成——
 * 坏文件直接返回错误，绝不打扰音频线程——随后无锁交给音频回调，切换是短交叉淡化而非硬切。
 * 即时生效（不等 ring 排空），并能跨 adm_monitor_switch_backend / adm_monitor_set_output_device
 * 存活。仅适用于双声道耳机监听：多声道扬声器输出与系统空间音频返回 ADM_ERROR_UNSUPPORTED。
 * 解析失败返回 ADM_ERROR_INVALID_ARGUMENT，文件打不开返回 ADM_ERROR_IO_ERROR；
 * 详细信息见 adm_monitor_last_error_message。
 */
adm_error_code_t adm_monitor_set_hptf(adm_monitor_t* monitor, const adm_hptf_config_t* config) ADM_API_NOEXCEPT;
adm_error_code_t adm_monitor_get_hptf_info(adm_monitor_t* monitor, adm_hptf_info_t* out) ADM_API_NOEXCEPT;

/* ── v1.38: editable in-memory HpTF parameters ────────────────────────────── */
typedef enum adm_hptf_band_type_t {
    ADM_HPTF_BAND_PEAKING = 0,
    ADM_HPTF_BAND_LOW_SHELF = 1,
    ADM_HPTF_BAND_HIGH_SHELF = 2,
    ADM_HPTF_BAND_LOW_PASS = 3,
    ADM_HPTF_BAND_HIGH_PASS = 4,
    ADM_HPTF_BAND_BAND_PASS = 5,
    ADM_HPTF_BAND_NOTCH = 6
} adm_hptf_band_type_t;

#ifdef __cplusplus
static_assert(sizeof(adm_hptf_band_type_t) == sizeof(int));
#endif

/* Set struct_size on EVERY element. All elements share the same struct_size, which is the
 * array stride, including when a newer caller appends fields. No pointers into this array
 * are retained after a setter returns. Disabled bands are retained and still validated. */
typedef struct adm_hptf_band_t {
    uint32_t struct_size;
    int32_t type;            /* adm_hptf_band_type_t */
    int32_t enabled;         /* 0 or 1 */
    uint32_t reserved_v1_38; /* 0 */
    double fc_hz;            /* finite, > 0 */
    double gain_db;          /* finite */
    double q;                /* finite, > 0; shelves use Q, not slope S */
} adm_hptf_band_t;

/* A complete, sample-rate-independent snapshot. At most 32 bands may be enabled.
 * band_count == 0 permits bands == NULL and still applies preamp_db. Zero bands and
 * a 0 dB preamp mean bypass. A zero-initialized preamp_mode is WARN_ONLY.
 * Set struct_size = sizeof(adm_hptf_parameters_t); reserved_v1_38 must be zero. */
typedef struct adm_hptf_parameters_t {
    uint32_t struct_size;
    uint32_t band_count;
    const adm_hptf_band_t* bands;
    double preamp_db;
    int32_t preamp_mode; /* adm_hptf_preamp_mode_t */
    uint32_t reserved_v1_38;
    uint64_t revision;
} adm_hptf_parameters_t;

/* Parse NUL-terminated UTF-8 AutoEq text without reading a file or opening an output device.
 * out_preamp_db and out_count are required. First call with out_bands == NULL, capacity == 0
 * to obtain the required count (including disabled bands); then initialize struct_size on
 * each caller-owned output element and call again. The first output element's struct_size is
 * the stride; every written element must have that size and fit the v1.38 band fields.
 * Insufficient capacity returns INVALID_ARGUMENT, sets out_count/out_preamp_db to the required
 * values, and leaves the band buffer unchanged. Other errors leave all outputs unchanged.
 * Extra bytes of newer band structures are preserved. Details use the context's last error. */
adm_error_code_t adm_hptf_parse_parametric_eq(adm_context_t* context,
                                              const char* text,
                                              double* out_preamp_db,
                                              adm_hptf_band_t* out_bands,
                                              uint32_t capacity,
                                              uint32_t* out_count) ADM_API_NOEXCEPT;

/* Validate, copy and apply an editor snapshot without file I/O. Design is synchronous on the
 * caller's CONTROL thread; serialize calls as required by adm_monitor_t. Do not call from an
 * audio callback. The input may be modified/freed on return. Failure preserves the previous
 * parameters and sound; successful calls are accepted targets, and applied_revision confirms
 * completion of the existing crossfade. Rapid updates retain the latest pending snapshot.
 * Parameters survive Monitor engine/device rebuilds. Saving remains the client's decision. */
adm_error_code_t adm_monitor_set_hptf_parameters(adm_monitor_t* monitor,
                                                 const adm_hptf_parameters_t* parameters) ADM_API_NOEXCEPT;

/* v1.50: independent left/right PEQ, published as one complete revision.
 * Empty paths/zero bands with 0 dB preamp mean no PEQ on that ear, but BOTH ears
 * receive the common AUTO_TRIM attenuation. Defaults remain WARN_ONLY.
 * All input storage is copied before return; an error preserves the whole previous pair.
 * Each ear permits at most 32 enabled bands; band stride follows adm_hptf_band_t. */
typedef struct adm_hptf_stereo_config_t {
    uint32_t struct_size;
    int32_t preamp_mode;
    const char* left_profile_path;
    const char* right_profile_path;
    uint64_t revision;
} adm_hptf_stereo_config_t;
typedef struct adm_hptf_stereo_parameters_t {
    uint32_t struct_size;
    int32_t preamp_mode;
    uint32_t left_band_count;
    uint32_t right_band_count;
    const adm_hptf_band_t* left_bands;
    const adm_hptf_band_t* right_bands;
    double left_preamp_db;
    double right_preamp_db;
    uint64_t revision;
} adm_hptf_stereo_parameters_t;
/* Initialize the OUTER struct_size only. Both embedded values describe the same
 * applied revision. enabled reflects the effective gain, including common trim.
 * Old single-profile getters return UNSUPPORTED without modifying their output
 * when the applied ear configurations differ; use this query in stereo clients. */
typedef struct adm_hptf_stereo_info_t {
    uint32_t struct_size;
    uint32_t reserved_v1_50;
    adm_hptf_info_t left;
    adm_hptf_info_t right;
} adm_hptf_stereo_info_t;
adm_error_code_t adm_monitor_set_hptf_stereo(adm_monitor_t* monitor,
                                             const adm_hptf_stereo_config_t* config) ADM_API_NOEXCEPT;
adm_error_code_t
adm_monitor_set_hptf_stereo_parameters(adm_monitor_t* monitor,
                                       const adm_hptf_stereo_parameters_t* parameters) ADM_API_NOEXCEPT;
adm_error_code_t adm_monitor_get_hptf_stereo_info(adm_monitor_t* monitor, adm_hptf_stereo_info_t* out) ADM_API_NOEXCEPT;

/*
 * v1.21: switch the audio output device live. `device_id` is a token from
 * adm_monitor_output_devices_json; NULL / "" selects the system default. The playhead,
 * play/pause state, current backend and live overrides are preserved across a brief device
 * re-open (a short audio gap is expected; no crossfade). Selecting a failed device retries it.
 * An unresolvable token falls back to the default device. Returns the device-open / backend
 * error.
 */
adm_error_code_t adm_monitor_set_output_device(adm_monitor_t* monitor, const char* device_id) ADM_API_NOEXCEPT;

/* Playback state for adm_monitor_status_t.state. */
typedef enum adm_monitor_state_t {
    ADM_MONITOR_STOPPED = 0,
    ADM_MONITOR_PLAYING = 1,
    ADM_MONITOR_PAUSED = 2
} adm_monitor_state_t;

/*
 * Polled status. Set struct_size = sizeof(adm_monitor_status_t) before the call; the library
 * writes only the fields that fit, so callers built against an older header stay compatible
 * as fields are appended in later minor versions.
 */
typedef struct adm_monitor_status_t {
    uint32_t struct_size;
    int32_t state; /* adm_monitor_state_t */
    uint64_t playhead_frames;
    uint64_t underruns;
    uint64_t buffered_frames;
    float ring_fill;            /* 0..1 ring occupancy */
    int32_t ended;              /* bool: reached end of material */
    int32_t failed;             /* bool: rendering failed or the output device was lost */
    uint64_t override_revision; /* v1.16: revision of the last applied live overrides */
} adm_monitor_status_t;
adm_error_code_t adm_monitor_get_status(adm_monitor_t* monitor, adm_monitor_status_t* out) ADM_API_NOEXCEPT;

/*
 * Polled per-channel peak / RMS of the most recently played block, plus program loudness
 * (LUFS) of the monitored output. The caller provides peak / rms buffers of `capacity` floats;
 * the library writes min(capacity, channels) values and sets out_count to the actual channel
 * count. peak or rms may be NULL to skip that metric.
 * Set struct_size = sizeof(adm_monitor_levels_t) before the call.
 *
 * v1.18: momentary_lufs / shortterm_lufs / integrated_lufs (ITU-R BS.1770, via libebur128).
 * -inf (HUGE_VALF negated) below the gate / when silent. Only written when struct_size covers
 * their offset, so a v1.17 caller's smaller struct is untouched.
 */
typedef struct adm_monitor_levels_t {
    uint32_t struct_size;
    uint32_t capacity;
    uint32_t out_count;
    float* peak;
    float* rms;
    float momentary_lufs;  /* v1.18: 400 ms window */
    float shortterm_lufs;  /* v1.18: 3 s window */
    float integrated_lufs; /* v1.18: gated, since the last seek */
} adm_monitor_levels_t;
adm_error_code_t adm_monitor_get_levels(adm_monitor_t* monitor, adm_monitor_levels_t* out) ADM_API_NOEXCEPT;

/*
 * Polled diagnostics buffer (append-only for the monitor's lifetime). Read the count, then
 * fetch entries [0, count). out_level receives an adm_log_level_t; the out_module /
 * out_message pointers are owned by the monitor and remain valid only until the next
 * adm_monitor_* call on the same monitor. Returns 1 on success, 0 on a bad index / args.
 */
uint32_t adm_monitor_log_count(adm_monitor_t* monitor) ADM_API_NOEXCEPT;
int adm_monitor_log_entry(adm_monitor_t* monitor,
                          uint32_t index,
                          int32_t* out_level,
                          const char** out_module,
                          const char** out_message) ADM_API_NOEXCEPT;

/* ── Producer-neutral realtime Scene stream (v1.35) ─────────────────────── */

/*
 * Thread/lifetime contract:
 * - One producer thread may call begin/configure/submit/signal_end.
 * - Control calls (backend/policy/orientation) may run concurrently with that producer, pull,
 *   and status/log polling; the implementation serialises them and latest pending values win.
 * - One audio thread may call pull concurrently; one additional thread may poll status/logs.
 * - create/destroy must not overlap any other call on the same handle.
 * - submit deep-copies every descriptor/state/event/PCM value before returning and retains no
 *   caller pointer. pull performs no allocation, locking, I/O, logging, or error-string update.
 * - The log holds this epoch, at most 4096 entries (errors replace the last when full); degradations count all.
 * Timeline values are signed samples in input_sample_rate. They identify media only and carry no
 * codec/source provenance. Canonical Cartesian axes are X=right, Y=front, Z=up. PCM remains
 * normalized float32 throughout; 1.0 is nominal full scale and legal overrange is not clipped.
 */

typedef enum adm_scene_element_role_t {
    ADM_SCENE_ELEMENT_OBJECT = 0,
    ADM_SCENE_ELEMENT_DIRECT_SPEAKER = 1,
    ADM_SCENE_ELEMENT_LFE = 2
} adm_scene_element_role_t;

typedef enum adm_scene_submit_status_t {
    ADM_SCENE_SUBMIT_ACCEPTED = 0,
    ADM_SCENE_SUBMIT_WOULD_BLOCK = 1,
    ADM_SCENE_SUBMIT_TIMED_OUT = 2,
    ADM_SCENE_SUBMIT_CLOSED = 3
} adm_scene_submit_status_t;

typedef enum adm_scene_stream_state_t {
    ADM_SCENE_STREAM_IDLE = 0,
    ADM_SCENE_STREAM_BUFFERING = 1,
    ADM_SCENE_STREAM_RUNNING = 2,
    ADM_SCENE_STREAM_DRAINING = 3,
    ADM_SCENE_STREAM_ENDED = 4,
    ADM_SCENE_STREAM_FAILED = 5
} adm_scene_stream_state_t;

typedef enum adm_scene_sample_format_t { ADM_SCENE_SAMPLE_F32 = 0 } adm_scene_sample_format_t;

typedef enum adm_scene_diagnostic_code_t {
    ADM_SCENE_DIAGNOSTIC_NONE = 0,
    ADM_SCENE_DIAGNOSTIC_SEMANTIC_DEGRADED = 1,
    ADM_SCENE_DIAGNOSTIC_DIRECT_SPEAKER_FALLBACK = 2,
    ADM_SCENE_DIAGNOSTIC_MISSING_LFE_OUTPUT = 3,
    ADM_SCENE_DIAGNOSTIC_INCOMPLETE_STATE = 4,
    ADM_SCENE_DIAGNOSTIC_TIMELINE_DISCONTINUITY = 5,
    ADM_SCENE_DIAGNOSTIC_BACKEND_FAILURE = 6
} adm_scene_diagnostic_code_t;

#define ADM_SCENE_STATE_ACTIVE (UINT64_C(1) << 0)
#define ADM_SCENE_STATE_LINEAR_GAIN (UINT64_C(1) << 1)
#define ADM_SCENE_STATE_POSITION (UINT64_C(1) << 2)
#define ADM_SCENE_STATE_EXTENT (UINT64_C(1) << 3)
#define ADM_SCENE_STATE_DIFFUSE (UINT64_C(1) << 4)
#define ADM_SCENE_STATE_DIVERGENCE (UINT64_C(1) << 5)
#define ADM_SCENE_STATE_CHANNEL_LOCK (UINT64_C(1) << 6)
#define ADM_SCENE_STATE_SCREEN_REFERENCE (UINT64_C(1) << 7)
#define ADM_SCENE_STATE_HEAD_LOCKED (UINT64_C(1) << 8)
#define ADM_SCENE_STATE_DIVERGENCE_RANGE (UINT64_C(1) << 9)
#define ADM_SCENE_STATE_CHANNEL_LOCK_MAX_DISTANCE (UINT64_C(1) << 10)

#define ADM_SCENE_FRAME_STATE_COMPLETE (UINT32_C(1) << 0)
#define ADM_SCENE_FRAME_WARMUP (UINT32_C(1) << 1)
#define ADM_SCENE_FRAME_DISCONTINUITY (UINT32_C(1) << 2)
#define ADM_SCENE_FRAME_CONCEALED (UINT32_C(1) << 3)

/* DISCONTINUITY is valid only on the first accepted frame after begin_epoch; later
 * discontinuities, gaps, and overlaps require another begin_epoch barrier. A frame
 * without STATE_COMPLETE, or with WARMUP, advances Renderer/resampler state and the
 * media timeline but contributes zero audible PCM. */

#define ADM_SCENE_PULL_BUFFERING (UINT32_C(1) << 0)
#define ADM_SCENE_PULL_UNDERRUN (UINT32_C(1) << 1)
#define ADM_SCENE_PULL_EOS (UINT32_C(1) << 2)
#define ADM_SCENE_PULL_FAILED (UINT32_C(1) << 3)

/* Renderer settings shared by all Scene creation and backend-switch entry points (including _ex).
 * Two-channel output is binaural only; speaker stereo returns ADM_ERROR_UNSUPPORTED.
 * output_layout may be NULL for SAF_BINAURAL or ROOM_BINAURAL ("binaural").
 * sofa_path NULL/"" selects the built-in KEMAR dataset. */
typedef struct adm_scene_renderer_config_t {
    uint32_t struct_size;
    int32_t renderer; /* adm_renderer_t: SAF, SAF_BINAURAL or TRIPLE_BALANCE (since v1.44) */
    const char* output_layout;
    const char* sofa_path;
    int32_t speaker_geometry;         /* adm_speaker_geometry_t */
    int32_t speaker_spread_mode;      /* adm_speaker_spread_mode_t */
    int32_t binaural_spread_mode;     /* adm_binaural_spread_mode_t */
    int32_t lfe_routing_mode;         /* adm_lfe_routing_mode_t */
    uint32_t object_smoothing_frames; /* 0 = disabled; maximum 48000 */
} adm_scene_renderer_config_t;

/* Zero capacities select the documented defaults: 32768 input samples, 64 MiB,
 * 8192 output frames, and a 4096-frame startup watermark. */
typedef struct adm_scene_stream_config_t {
    uint32_t struct_size;
    adm_scene_renderer_config_t rendering;
    uint32_t input_sample_rate;
    uint32_t output_sample_rate;
    uint32_t input_queue_samples;
    uint32_t output_ring_frames;
    uint32_t startup_watermark_frames;
    uint32_t reserved_v1_35;
    uint64_t input_queue_bytes;
} adm_scene_stream_config_t;

/* One ID/name pair used by content/programme membership. Strings and arrays are
 * borrowed only for configure_generation and recursively copied before return. */
typedef struct adm_scene_semantic_entity_t {
    uint32_t struct_size;
    uint32_t reserved_v1_35;
    const char* id;
    const char* name;
} adm_scene_semantic_entity_t;

/* Optional ADM identity used by mradm.semantic-policy.v1 selectors. Elements with
 * the same non-empty object_id are evaluated as tracks/channels of one AudioObject. */
typedef struct adm_scene_semantic_identity_t {
    uint32_t struct_size;
    uint32_t reserved_v1_35;
    const char* object_id;
    const char* object_name;
    const char* track_uid;
    int32_t has_importance;
    int32_t importance;
    int32_t has_dialogue_id;
    int32_t dialogue_id;
    uint32_t content_count;
    const adm_scene_semantic_entity_t* contents;
    uint32_t programme_count;
    const adm_scene_semantic_entity_t* programmes;
} adm_scene_semantic_identity_t;

/* One independently-rendered mono source. Strings and this descriptor are borrowed
 * only for adm_scene_stream_configure_generation; the stream copies them before return. */
typedef struct adm_scene_element_descriptor_t {
    uint32_t struct_size;
    int32_t role; /* adm_scene_element_role_t */
    uint64_t element_id;
    const char* speaker_label; /* optional DirectSpeakers/LFE label */
    uint64_t flags;
    int32_t has_position;
    uint32_t reserved_v1_35;
    float position_x;                                       /* [-1, 1], +right */
    float position_y;                                       /* [-1, 1], +front */
    float position_z;                                       /* [-1, 1], +up */
    const adm_scene_semantic_identity_t* semantic_identity; /* optional */
} adm_scene_element_descriptor_t;

/* Canonical Renderer/ADM state. valid_fields determines which values are meaningful;
 * no optional value is encoded with NaN or a magic scalar. linear_gain is finite and
 * non-negative; Cartesian coordinates are [-1, 1]; extent/diffuse/divergence are [0, 1]. */
typedef struct adm_scene_object_state_t {
    uint32_t struct_size;
    uint32_t reserved_v1_35;
    uint64_t valid_fields;
    int32_t active;
    float linear_gain;
    float position_x;
    float position_y;
    float position_z;
    float extent_width;
    float extent_height;
    float extent_depth;
    float diffuse;
    float divergence;
    int32_t channel_lock;
    int32_t screen_reference;
    int32_t head_locked;
    float divergence_azimuth_range;  /* finite, >= 0; default 45 degrees */
    float divergence_position_range; /* finite, >= 0; default 0 */
    int32_t has_channel_lock_max_distance;
    float channel_lock_max_distance; /* finite, >= 0 when present */
} adm_scene_object_state_t;

typedef struct adm_scene_pcm_plane_t {
    uint32_t struct_size;
    uint32_t reserved_v1_35;
    uint64_t element_id;
    const float* samples; /* may be NULL only when has_signal == 0 */
    uint32_t sample_count;
    uint32_t stride; /* adjacent-sample float stride; must be >= 1 when has_signal */
    int32_t has_signal;
    uint32_t reserved2_v1_35;
} adm_scene_pcm_plane_t;

typedef struct adm_scene_initial_state_t {
    uint32_t struct_size;
    uint32_t reserved_v1_35;
    uint64_t element_id;
    adm_scene_object_state_t state;
} adm_scene_initial_state_t;

typedef struct adm_scene_metadata_update_t {
    uint32_t struct_size;
    uint32_t reserved_v1_35;
    uint64_t element_id;
    uint32_t offset_samples;
    uint32_t ramp_duration_samples; /* changed continuous fields only; unrelated ramps retain their deadlines */
    int32_t jump_position;          /* non-zero forces an instantaneous target unless policy disables honoring it */
    uint32_t reserved2_v1_35;
    uint64_t changed_fields;
    adm_scene_object_state_t state; /* complete target state; head_locked switches at offset_samples, without a ramp */
} adm_scene_metadata_update_t;

/* PCM/state/update arrays use their first element's struct_size as the stride. All
 * elements in one array must use the same struct_size. The complete view remains owned
 * by the caller and only has to stay alive until submit returns. */
typedef struct adm_scene_frame_t {
    uint32_t struct_size;
    uint32_t flags;
    uint64_t epoch_id;
    uint64_t generation_id;
    int64_t media_sample_start;
    uint32_t duration_samples;
    uint32_t pcm_count;
    const adm_scene_pcm_plane_t* pcm;
    uint32_t initial_state_count;
    uint32_t metadata_update_count;
    const adm_scene_initial_state_t* initial_states;
    const adm_scene_metadata_update_t* metadata_updates;
} adm_scene_frame_t;

typedef struct adm_scene_output_format_t {
    uint32_t struct_size;
    int32_t sample_format; /* adm_scene_sample_format_t */
    uint32_t sample_rate;
    uint32_t channels;
    int32_t interleaved; /* always non-zero in v1.35 */
    uint32_t reserved_v1_35;
} adm_scene_output_format_t;

typedef struct adm_scene_pull_result_t {
    uint32_t struct_size;
    uint32_t flags;
    uint64_t epoch_id;
    uint64_t first_media_frame;
    uint32_t media_frames;
    uint32_t requested_frames;
} adm_scene_pull_result_t;

typedef struct adm_scene_stream_status_t {
    uint32_t struct_size;
    int32_t state; /* adm_scene_stream_state_t */
    uint64_t epoch_id;
    uint64_t generation_id;
    uint64_t queued_input_samples;
    uint64_t queued_input_bytes;
    uint64_t buffered_output_frames;
    uint64_t media_frames_pulled;
    uint64_t underruns;
    uint64_t semantic_degradations;
    uint64_t semantic_policy_revision;
    float ring_fill;
    int32_t ended;
    int32_t failed;
} adm_scene_stream_status_t;

typedef struct adm_scene_diagnostic_t {
    uint32_t struct_size;
    int32_t level; /* adm_log_level_t */
    int32_t code;  /* adm_scene_diagnostic_code_t */
    uint32_t reserved_v1_35;
    uint64_t epoch_id;
    uint64_t generation_id;
    uint64_t element_id;
    uint64_t field_mask;
    const char* message; /* stream-owned until the next non-pull stream call */
} adm_scene_diagnostic_t;

#ifdef __cplusplus
static_assert(sizeof(adm_scene_element_role_t) == sizeof(int));
static_assert(sizeof(adm_scene_submit_status_t) == sizeof(int));
static_assert(sizeof(adm_scene_stream_state_t) == sizeof(int));
static_assert(sizeof(adm_scene_sample_format_t) == sizeof(int));
static_assert(sizeof(adm_scene_diagnostic_code_t) == sizeof(int));
#endif

adm_error_code_t adm_create_scene_stream(adm_context_t* context,
                                         const adm_scene_stream_config_t* config,
                                         adm_scene_stream_t** out) ADM_API_NOEXCEPT;
/* Measured directions for SAF VBAP (v1.54) and Triple Balance (v1.55). JSON requires STANDARD in speaker_geometry.
 * NULL json uses the configured preset. The stream owns its geometry after the call. */
adm_error_code_t adm_create_scene_stream_with_speaker_geometry(adm_context_t* context,
                                                               const adm_scene_stream_config_t* config,
                                                               const char* json,
                                                               adm_scene_stream_t** out) ADM_API_NOEXCEPT;
void adm_destroy_scene_stream(adm_scene_stream_t* stream) ADM_API_NOEXCEPT;
const char* adm_scene_stream_last_error_message(const adm_scene_stream_t* stream) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_get_output_format(adm_scene_stream_t* stream,
                                                    adm_scene_output_format_t* out) ADM_API_NOEXCEPT;
adm_error_code_t
adm_scene_stream_begin_epoch(adm_scene_stream_t* stream, uint64_t epoch_id, int64_t target_sample) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_configure_generation(adm_scene_stream_t* stream,
                                                       uint64_t epoch_id,
                                                       uint64_t generation_id,
                                                       const adm_scene_element_descriptor_t* elements,
                                                       uint32_t element_count) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_submit_frame(adm_scene_stream_t* stream,
                                               const adm_scene_frame_t* frame,
                                               uint32_t timeout_ms,
                                               int32_t* out_submit_status) ADM_API_NOEXCEPT;
adm_error_code_t
adm_scene_stream_signal_end(adm_scene_stream_t* stream, uint64_t epoch_id, int64_t end_sample) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_pull(adm_scene_stream_t* stream,
                                       float* interleaved_output,
                                       uint32_t frames,
                                       adm_scene_pull_result_t* result) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_get_status(adm_scene_stream_t* stream,
                                             adm_scene_stream_status_t* out) ADM_API_NOEXCEPT;
/* Prepare the new renderer synchronously. On success it takes over at the next worker
 * slice with a 2048-input-frame crossfade; on error the current renderer is retained.
 * The resolved output channel count must remain unchanged. */
adm_error_code_t adm_scene_stream_switch_backend(adm_scene_stream_t* stream,
                                                 const adm_scene_renderer_config_t* config) ADM_API_NOEXCEPT;
/* Same yaw/pitch/roll convention and finite-value validation as the monitor API. */
adm_error_code_t adm_scene_stream_set_listener_orientation(adm_scene_stream_t* stream,
                                                           float yaw_deg,
                                                           float pitch_deg,
                                                           float roll_deg) ADM_API_NOEXCEPT;
/* Parse and replace the full in-memory mradm.semantic-policy.v1 document. NULL/""
 * clears it. A failed update leaves the previous policy and revision active. */
adm_error_code_t adm_scene_stream_set_semantic_policy_json(adm_scene_stream_t* stream,
                                                           const char* json,
                                                           uint64_t revision) ADM_API_NOEXCEPT;
uint32_t adm_scene_stream_log_count(adm_scene_stream_t* stream) ADM_API_NOEXCEPT;
int adm_scene_stream_log_entry(adm_scene_stream_t* stream,
                               uint32_t index,
                               adm_scene_diagnostic_t* out) ADM_API_NOEXCEPT;

/* ── Scene device playback (v1.36) ─────────────────────────────────────────
 * A device output retains the stream engine and exclusively consumes its PCM.
 * While attached, direct stream_pull and stream_begin_epoch are rejected; use
 * output_begin_epoch to park playback and reset both the device and Scene queue.
 * The producer still configures/submits/signals through the stream handle.
 * Output controls and status calls are serialized internally. create/destroy
 * must not overlap other calls on that output. Destroying the stream handle
 * first is safe, but prevents further producer calls. No callbacks enter Rust.
 */
typedef struct adm_scene_output_t adm_scene_output_t;
typedef enum adm_scene_output_kind_t {
    ADM_SCENE_OUTPUT_SYSTEM_SPATIAL = 0,
    ADM_SCENE_OUTPUT_STEREO = 1,
    ADM_SCENE_OUTPUT_NULL = 2 /* Timer-driven, no hardware; intended for tests. */
} adm_scene_output_kind_t;
typedef enum adm_scene_output_state_t {
    ADM_SCENE_OUTPUT_PAUSED = 0,
    ADM_SCENE_OUTPUT_PLAYING = 1,
    ADM_SCENE_OUTPUT_BUFFERING = 2,
    ADM_SCENE_OUTPUT_DRAINING = 3,
    ADM_SCENE_OUTPUT_ENDED = 4,
    ADM_SCENE_OUTPUT_FAILED = 5
} adm_scene_output_state_t;
typedef enum adm_scene_output_clock_t {
    ADM_SCENE_OUTPUT_CLOCK_CALLBACK = 0, /* Previous callback consumed; not a DAC clock. */
    ADM_SCENE_OUTPUT_CLOCK_MEDIA = 1     /* System media PTS clock, excluding padding/gaps. */
} adm_scene_output_clock_t;
typedef struct adm_scene_output_config_t {
    uint32_t struct_size;
    int32_t kind;
    const char* output_layout; /* Canonical speaker layout for system-spatial. */
    const char* device_id;     /* Stereo: monitor_output_devices_json token; NULL = default. */
    int32_t speaker_geometry;
    uint32_t reserved_v1_36;
} adm_scene_output_config_t;
typedef struct adm_scene_output_status_t {
    uint32_t struct_size;
    int32_t state;
    uint64_t epoch_id;
    uint64_t consumed_frames;
    uint64_t presented_frames;
    uint64_t queued_frames;
    uint64_t underruns;
    int32_t clock_kind;
    int32_t recovering;
    int32_t failed;
    int32_t ended;
} adm_scene_output_status_t;

/* Creation starts the device paused. Strings are copied before return. Status
 * frames are output-rate frames relative to the current epoch's target; only
 * presented_frames drives a playback UI. ended means the device drained media. */
adm_error_code_t adm_create_scene_output(adm_context_t* context,
                                         const adm_scene_stream_t* stream,
                                         const adm_scene_output_config_t* config,
                                         adm_scene_output_t** out) ADM_API_NOEXCEPT;
void adm_destroy_scene_output(adm_scene_output_t* output) ADM_API_NOEXCEPT;
const char* adm_scene_output_last_error_message(const adm_scene_output_t* output) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_output_play(adm_scene_output_t* output) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_output_pause(adm_scene_output_t* output) ADM_API_NOEXCEPT;
/* Ends paused. The producer configures the new generation and submits frames,
 * then explicitly restores its play/pause intent. epoch must strictly increase. */
adm_error_code_t
adm_scene_output_begin_epoch(adm_scene_output_t* output, uint64_t epoch, int64_t target_sample) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_output_set_volume(adm_scene_output_t* output, float gain) ADM_API_NOEXCEPT;

/* v1.37: 同 adm_monitor_set_hptf，作用于 Scene 推流的设备绑定立体声输出。补偿施加在
 * 限幅器**上游**，因此被提升的频段仍受 -1 dBFS 天花板保护。系统空间音频输出（多声道床交由
 * OS 做 HRTF）返回 ADM_ERROR_UNSUPPORTED；裸 adm_scene_stream_pull 的调用方自行输出，
 * 不受影响。 */
adm_error_code_t adm_scene_output_set_hptf(adm_scene_output_t* output,
                                           const adm_hptf_config_t* config) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_output_get_hptf_info(adm_scene_output_t* output, adm_hptf_info_t* out) ADM_API_NOEXCEPT;
/* v1.39: prepare a profile without holding the output control/error mutex. The caller keeps
 * output alive until this call returns. May run concurrently with submission, status, transport,
 * listener updates and epoch resets. Serialize profile setters to preserve request order.
 * out_error is required, set to NULL on entry, and owns any returned UTF-8 error string;
 * free it with adm_free_string. This call does not change the borrowed last-error message. */
adm_error_code_t adm_scene_output_set_hptf_ex(const adm_scene_output_t* output,
                                              const adm_hptf_config_t* config,
                                              char** out_error) ADM_API_NOEXCEPT;
/* v1.38: same snapshot/ownership semantics as adm_monitor_set_hptf_parameters. Applicable to
 * device-bound stereo output only. Re-submit parameters when creating a NEW output session. */
adm_error_code_t adm_scene_output_set_hptf_parameters(adm_scene_output_t* output,
                                                      const adm_hptf_parameters_t* parameters) ADM_API_NOEXCEPT;
/* v1.50: same atomic pair and ownership contract as the Monitor stereo setters. */
adm_error_code_t adm_scene_output_set_hptf_stereo(adm_scene_output_t* output,
                                                  const adm_hptf_stereo_config_t* config) ADM_API_NOEXCEPT;
adm_error_code_t
adm_scene_output_set_hptf_stereo_parameters(adm_scene_output_t* output,
                                            const adm_hptf_stereo_parameters_t* parameters) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_output_get_hptf_stereo_info(adm_scene_output_t* output,
                                                       adm_hptf_stereo_info_t* out) ADM_API_NOEXCEPT;
/* Preparation does not hold the output control/error mutex. out_error is required;
 * free any returned message with adm_free_string. Keep output alive and serialize setters. */
adm_error_code_t adm_scene_output_set_hptf_stereo_ex(const adm_scene_output_t* output,
                                                     const adm_hptf_stereo_config_t* config,
                                                     char** out_error) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_output_get_status(adm_scene_output_t* output,
                                             adm_scene_output_status_t* out) ADM_API_NOEXCEPT;

/* v1.36: synchronous backend preparation with an owned per-call error string.
 * Does not touch the stream's borrowed last-error storage, so a loader thread
 * can run concurrently with the producer without serializing error borrowing.
 * *out_error is NULL on success; release any returned string with adm_free_string. */
adm_error_code_t adm_scene_stream_switch_backend_ex(const adm_scene_stream_t* stream,
                                                    const adm_scene_renderer_config_t* config,
                                                    char** out_error) ADM_API_NOEXCEPT;
/* As switch_backend_ex, with the same JSON and preset rules as Scene creation. */
adm_error_code_t adm_scene_stream_switch_backend_with_speaker_geometry(const adm_scene_stream_t* stream,
                                                                       const adm_scene_renderer_config_t* config,
                                                                       const char* json,
                                                                       char** out_error) ADM_API_NOEXCEPT;

/* ── Native room rendering (v1.46, additive) ────────────────────────────────
 * Load, inspect and creation may allocate and read files. Active sessions retain resources in memory.
 * Room APIs run outside audio-device callbacks. Room changes retain the listener HRIR and metres_per_unit.
 * Changes prepare in the background. Failure keeps the audible room, and only the newest pending request survives.
 * Existing lifetime and serialization rules apply. Scene room setters do not borrow last-error storage.
 */
/* v1.48: session quality is fixed. Legacy entry points select EXACT. REALTIME staggers reflection updates.
 * v1.51 adds LIGHT with shorter kernels and fewer reflections. See docs/adr/0020-room-quality-tiers.md. */
typedef enum adm_room_quality_t {
    ADM_ROOM_QUALITY_EXACT = 0,
    ADM_ROOM_QUALITY_REALTIME = 1,
    ADM_ROOM_QUALITY_LIGHT = 2
} adm_room_quality_t;

typedef struct adm_room_t adm_room_t;
typedef struct adm_room_config_t {
    uint32_t struct_size;
    uint32_t reserved;
    const adm_room_t* room;
    const char* hrir_manifest; /* UTF-8 SOFA, HRIR or collection directory/index; NULL uses SOFA/package default */
    double metres_per_unit;    /* 0: automatic room mapping (default); [0.01, 100]: fixed metres/unit */
    double late_level_db;      /* v1.52: [-30, 6] dB relative to package late_energy; 0 when omitted by struct_size. */
    /* v1.53: optional UTF-8 JSON array, e.g. [{"id":3,"late_send_gain":0}].
     * early_gain and late_send_gain are independent linear gains [0,2], default 1.
     * Source ID = file scene track (1-based) or Scene element_id. Full-range sources only.
     * Borrowed during the call. NULL or [] selects unity for all sources. */
    const char* source_levels_json;
} adm_room_config_t;

adm_error_code_t adm_room_load(adm_context_t* context, const char* manifest, adm_room_t** out) ADM_API_NOEXCEPT;
void adm_room_destroy(adm_room_t* room) ADM_API_NOEXCEPT;
/* Borrowed until room destruction. */
const char* adm_room_manifest_json(const adm_room_t* room) ADM_API_NOEXCEPT;
/* Owned UTF-8 JSON. Free with adm_free_string. Sets *out_json=NULL on failure. */
adm_error_code_t
adm_room_inspect(adm_context_t* context, const adm_room_config_t* config, char** out_json) ADM_API_NOEXCEPT;
/* Copies/retains config; caller may destroy its room handle immediately. NULL clears. */
adm_error_code_t adm_render_options_set_room(adm_render_options_t* options,
                                             const adm_room_config_t* config) ADM_API_NOEXCEPT;
/* Existing nested Scene structures keep their ABI layout. rendering.renderer must
 * be ADM_RENDERER_ROOM_BINAURAL; the extra room config is passed separately. */
adm_error_code_t adm_create_scene_stream_with_room(adm_context_t* context,
                                                   const adm_scene_stream_config_t* config,
                                                   const adm_room_config_t* room,
                                                   adm_scene_stream_t** out) ADM_API_NOEXCEPT;
/* v1.47: mradm.screen-config v1 JSON is copied and validated. NULL clears the
 * options screen configuration. Existing non-opaque structures retain their layout.
 * No reproduction screen means unchanged positions. Room rendering only. */
adm_error_code_t adm_render_options_set_screen_config_json(adm_render_options_t* options,
                                                           const char* json) ADM_API_NOEXCEPT;
/* Screen geometry is fixed for the session and survives epoch/room changes.
 * NULL screen_json is identical to adm_create_scene_stream_with_room. */
adm_error_code_t adm_create_scene_stream_with_room_ex(adm_context_t* context,
                                                      const adm_scene_stream_config_t* config,
                                                      const adm_room_config_t* room,
                                                      const char* screen_json,
                                                      adm_scene_stream_t** out) ADM_API_NOEXCEPT;
/* Setting or clearing the room config preserves the quality selected in the options. */
adm_error_code_t adm_render_options_set_room_quality(adm_render_options_t* options,
                                                     adm_room_quality_t quality) ADM_API_NOEXCEPT;
adm_error_code_t adm_room_inspect_with_quality(adm_context_t* context,
                                               const adm_room_config_t* config,
                                               adm_room_quality_t quality,
                                               char** out_json) ADM_API_NOEXCEPT;
adm_error_code_t adm_create_scene_stream_with_room_quality(adm_context_t* context,
                                                           const adm_scene_stream_config_t* config,
                                                           const adm_room_config_t* room,
                                                           adm_room_quality_t quality,
                                                           const char* screen_json,
                                                           adm_scene_stream_t** out) ADM_API_NOEXCEPT;
/* Room switches retain the quality selected when the session was created. */
/* out_request and out_error are required. Revision is nonzero on acceptance.
 * out_error owns any synchronous error text; use adm_free_string. Preparation
 * failures are reported asynchronously by the status JSON. */
adm_error_code_t adm_monitor_switch_room(adm_monitor_t* monitor,
                                         const adm_room_config_t* config,
                                         uint64_t* out_request,
                                         char** out_error) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_switch_room(const adm_scene_stream_t* stream,
                                              const adm_room_config_t* config,
                                              uint64_t* out_request,
                                              char** out_error) ADM_API_NOEXCEPT;
/* Owned mradm.room-status v1 JSON: state (applied/preparing/transitioning/draining/failed),
 * requested_revision, applied_revision, transition_sample, material_frames,
 * tail_frames (finite support), buffer_frames (algorithm FIFO), constrained_sources,
 * message. Does not claim device/head-motion latency. */
adm_error_code_t adm_monitor_room_status_json(const adm_monitor_t* monitor, char** out_json) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_room_status_json(const adm_scene_stream_t* stream, char** out_json) ADM_API_NOEXCEPT;
/* Latest worker snapshot of actual ray-constrained room coordinates, metres.
 * IDs are the submitted Scene element IDs; file source IDs start at 1 in scene track order. */
adm_error_code_t
adm_monitor_room_source_json(const adm_monitor_t* monitor, uint64_t element_id, char** out_json) ADM_API_NOEXCEPT;
adm_error_code_t adm_scene_stream_room_source_json(const adm_scene_stream_t* stream,
                                                   uint64_t element_id,
                                                   char** out_json) ADM_API_NOEXCEPT;

#ifdef __cplusplus
} /* extern "C" */
#endif
