using System;
using System.Runtime.InteropServices;

namespace MacinRender.Gui.Interop;

/// <summary>
/// P/Invoke 绑定:每个声明逐一对应 include/adm/c_api.h(stable v1.33)的导出函数。
/// 用 LibraryImport 源生成器(NativeAOT 友好,无运行时反射 marshalling stub)。
/// 字符串统一 UTF-8;owned char* 返回值用 IntPtr,调用方决定是否 adm_free_string。
/// 进度回调/userData 用 IntPtr(函数指针 + GCHandle),具体类型在服务层处理。
/// </summary>
internal static partial class NativeMethods
{
    private const string Lib = "mradm_capi";

    // ── 版本 ──
    [LibraryImport(Lib)]
    internal static partial int adm_api_version_major();

    [LibraryImport(Lib)]
    internal static partial int adm_api_version_minor();

    [LibraryImport(Lib)]
    internal static partial int adm_api_version_patch();

    // ── context ──
    [LibraryImport(Lib)]
    internal static partial AdmContextHandle adm_create_context();

    [LibraryImport(Lib)]
    internal static partial void adm_destroy_context(IntPtr context);

    [LibraryImport(Lib)]
    internal static partial IntPtr adm_context_last_error_message(AdmContextHandle context);

    // ── options:生命周期 ──
    [LibraryImport(Lib)]
    internal static partial AdmRenderOptionsHandle adm_create_render_options();

    [LibraryImport(Lib)]
    internal static partial void adm_destroy_render_options(IntPtr opts);

    // ── options:setter ──
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_renderer(AdmRenderOptionsHandle opts,
        AdmRenderer renderer);

    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_render_options_set_output_layout(AdmRenderOptionsHandle opts,
        string layout);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_output_bit_depth(AdmRenderOptionsHandle opts,
        AdmOutputBitDepth depth);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_loudness_target(AdmRenderOptionsHandle opts,
        double lufs);

    [LibraryImport(Lib)]
    internal static partial void adm_render_options_set_peak_limit(AdmRenderOptionsHandle opts, int enabled);

    [LibraryImport(Lib)]
    internal static partial void adm_render_options_set_monitor_system_spatial(AdmRenderOptionsHandle opts, int enabled);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_peak_limit_dbtp(AdmRenderOptionsHandle opts,
        double dbtp);

    [LibraryImport(Lib)]
    internal static partial void adm_render_options_set_peak_normalize_to_limit(AdmRenderOptionsHandle opts,
        int enabled);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_opus_bitrate_per_ch_kbps(AdmRenderOptionsHandle opts,
        uint kbps);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_apac_bitrate_kbps(AdmRenderOptionsHandle opts,
        uint kbps);

    [LibraryImport(Lib)]
    internal static partial void adm_render_options_set_apac_drc_music(AdmRenderOptionsHandle opts, int enabled);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_apac_container(AdmRenderOptionsHandle opts,
        AdmApacContainer container);

    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_render_options_set_sofa_path(AdmRenderOptionsHandle opts,
        string? sofaPath);

    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_render_options_set_semantic_policy_json(AdmRenderOptionsHandle opts,
        string? json);

    // 输出时间裁切(秒)。取语义报告时渲极短窗口(报告是场景级、与窗口无关)以降本。
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_render_start_sec(AdmRenderOptionsHandle opts,
        double sec);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_render_end_sec(AdmRenderOptionsHandle opts, double sec);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_speaker_spread_mode(AdmRenderOptionsHandle opts,
        AdmSpeakerSpreadMode mode);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_triple_balance_mode(AdmRenderOptionsHandle opts,
        AdmTripleBalanceMode mode);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_speaker_geometry(AdmRenderOptionsHandle opts,
        AdmSpeakerGeometry geometry);

    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_render_options_set_speaker_geometry_file(AdmRenderOptionsHandle opts,
        string path, out IntPtr error);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_direct_speakers_routing_mode(
        AdmRenderOptionsHandle opts, AdmDirectSpeakersRoutingMode mode);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_binaural_spread_mode(AdmRenderOptionsHandle opts,
        AdmBinauralSpreadMode mode);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_options_set_lfe_routing_mode(AdmRenderOptionsHandle opts,
        AdmLfeRoutingMode mode);

    [LibraryImport(Lib)]
    internal static partial void adm_render_options_set_cancel_token(AdmRenderOptionsHandle opts,
        AdmCancelTokenHandle token);

    // ── 取消(token 跨线程安全) ──
    [LibraryImport(Lib)]
    internal static partial AdmCancelTokenHandle adm_create_cancel_token();

    [LibraryImport(Lib)]
    internal static partial void adm_destroy_cancel_token(IntPtr token);

    [LibraryImport(Lib)]
    internal static partial void adm_cancel(AdmCancelTokenHandle token);

    [LibraryImport(Lib)]
    internal static partial void adm_reset_cancel_token(AdmCancelTokenHandle token);

    // ── 渲染(结构化进度 v2) ──
    // progress = delegate* unmanaged[Cdecl]<AdmProgressEventV2*, IntPtr, void> 的地址;NULL 表示不要进度。
    // userData = GCHandle.ToIntPtr。output 可为 null(自动派生路径)。
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_render_file_ex2(AdmContextHandle context, string inputPath,
        string? outputPath, AdmRenderOptionsHandle opts, IntPtr progress, IntPtr userData,
        out AdmRenderResultHandle result);

    // ── export(写回生效 ADM,v1.13)──
    // 应用 opts 携带的语义策略,把改写后的 ADM 写到 outputPath(复用源 PCM/chna,bit-exact)。
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_export_file(AdmContextHandle context, string inputPath,
        string outputPath, AdmRenderOptionsHandle opts);

    // ── result ──
    [LibraryImport(Lib)]
    internal static partial void adm_destroy_render_result(IntPtr result);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_result_error_code(AdmRenderResultHandle result);

    // 返回值 const char*,由 result 拥有,勿 free。
    [LibraryImport(Lib)]
    internal static partial IntPtr adm_render_result_message(AdmRenderResultHandle result);

    [LibraryImport(Lib)]
    internal static partial IntPtr adm_render_result_output_path(AdmRenderResultHandle result);

    // 返回 1 表示有值并写入 out;0 表示该指标缺失。
    [LibraryImport(Lib)]
    internal static partial int adm_render_result_loudness_lufs(AdmRenderResultHandle result, out double value);

    [LibraryImport(Lib)]
    internal static partial int adm_render_result_peak_dbtp(AdmRenderResultHandle result, out double value);

    [LibraryImport(Lib)]
    internal static partial uint adm_render_result_log_count(AdmRenderResultHandle result);

    // 返回 1 表示 index 有效并写入各 out;module/message 是 result 拥有的 const char*,勿 free。
    [LibraryImport(Lib)]
    internal static partial int adm_render_result_log_entry(AdmRenderResultHandle result, uint index,
        out AdmLogLevel level, out IntPtr module, out IntPtr message);

    // ── owned string 释放 ──
    [LibraryImport(Lib)]
    internal static partial void adm_free_string(IntPtr s);

    // ── 查询(JSON-out,out 字符串由调用方 adm_free_string) ──
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_output_formats_json(AdmContextHandle context, out IntPtr outJson);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_capabilities_json(AdmContextHandle context, out IntPtr outJson);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_render_support_matrix_json(AdmContextHandle context, out IntPtr outJson);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_layouts_json(AdmContextHandle context, out IntPtr outJson);

    // ── probe / scene info ──
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_probe_file(AdmContextHandle context, string inputPath,
        out AdmSceneInfoHandle info);

    [LibraryImport(Lib)]
    internal static partial void adm_destroy_scene_info(IntPtr info);

    [LibraryImport(Lib)]
    internal static partial uint adm_scene_info_sample_rate(AdmSceneInfoHandle info);

    [LibraryImport(Lib)]
    internal static partial uint adm_scene_info_channels(AdmSceneInfoHandle info);

    [LibraryImport(Lib)]
    internal static partial ulong adm_scene_info_frames(AdmSceneInfoHandle info);

    [LibraryImport(Lib)]
    internal static partial double adm_scene_info_duration_seconds(AdmSceneInfoHandle info);

    [LibraryImport(Lib)]
    internal static partial uint adm_scene_info_programme_count(AdmSceneInfoHandle info);

    [LibraryImport(Lib)]
    internal static partial uint adm_scene_info_object_count(AdmSceneInfoHandle info);

    // ── 语义编辑:结构化 inspect / 策略模板(JSON-out,out 字符串由调用方 adm_free_string) ──
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_inspect_file_json(AdmContextHandle context, string inputPath,
        out IntPtr outJson);

    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_policy_template_json(AdmContextHandle context, string inputPath,
        out IntPtr outJson);

    // ── 生效语义报告:capture 开关 + 从 result 读回(report 拥有,勿 free;未启用为 NULL) ──
    [LibraryImport(Lib)]
    internal static partial void adm_render_options_set_capture_semantic_report(AdmRenderOptionsHandle opts,
        int enabled);

    [LibraryImport(Lib)]
    internal static partial IntPtr adm_render_result_semantic_report_json(AdmRenderResultHandle result);

    // ── 预览会话(试听):create 一次 apply 内存 policy,render_window_v2 渲窗口到文件 ──
    // progress/userData 同 adm_render_file_ex2;outputPath 可为 null(自动派生)。
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_create_preview_session(AdmContextHandle context, string inputPath,
        AdmRenderOptionsHandle opts, out AdmPreviewSessionHandle session);

    [LibraryImport(Lib)]
    internal static partial void adm_destroy_preview_session(IntPtr session);

    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_preview_render_window_v2(AdmPreviewSessionHandle session,
        double startSec, double endSec, string? outputPath, IntPtr progress, IntPtr userData,
        out AdmRenderResultHandle result);

    // ── 实时监听(v1.15–v1.21;状态/电平/日志均轮询,无回调) ──
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_create_monitor(AdmContextHandle context, string inputPath,
        AdmRenderOptionsHandle opts, out AdmMonitorHandle outMonitor);

    // v1.21: 创建时指定输出设备(deviceId 为 null/"" = 默认设备)。
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_create_monitor_ex(AdmContextHandle context, string inputPath,
        AdmRenderOptionsHandle opts, string? deviceId, out AdmMonitorHandle outMonitor);

    // v1.21: 枚举输出设备(JSON-out,out 字符串由调用方 adm_free_string)。
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_output_devices_json(AdmContextHandle context, out IntPtr outJson);

    // v1.21: 播放中即时切换输出设备(deviceId 为 null/"" = 默认设备)。
    [LibraryImport(Lib, StringMarshalling = StringMarshalling.Utf8)]
    internal static partial AdmErrorCode adm_monitor_set_output_device(AdmMonitorHandle monitor, string? deviceId);

    [LibraryImport(Lib)]
    internal static partial void adm_destroy_monitor(IntPtr monitor);

    [LibraryImport(Lib)]
    internal static partial IntPtr adm_monitor_last_error_message(AdmMonitorHandle monitor);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_play(AdmMonitorHandle monitor);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_pause(AdmMonitorHandle monitor);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_seek(AdmMonitorHandle monitor, double seconds);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_set_loop(AdmMonitorHandle monitor, double startSeconds,
        double endSeconds);

    // overrides = 指向 AdmMonitorOverride[count] 的原生内存(每元素 StructSize 作 stride);count==0 时可为 NULL。
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_set_overrides(AdmMonitorHandle monitor, IntPtr overrides,
        uint count, ulong revision);

    // v1.22:实时听者头部朝向(yaw/pitch/roll 度;yaw +左)。Apple 与 SAF 双耳监听后端实装,其它后端忽略。
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_set_listener_orientation(AdmMonitorHandle monitor,
        float yawDeg, float pitchDeg, float rollDeg);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_switch_backend(AdmMonitorHandle monitor,
        AdmRenderOptionsHandle opts);

    // status/levels:调用方先把 StructSize 设为 sizeof(struct)。
    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_get_status(AdmMonitorHandle monitor, ref AdmMonitorStatus outStatus);

    [LibraryImport(Lib)]
    internal static partial AdmErrorCode adm_monitor_get_levels(AdmMonitorHandle monitor, ref AdmMonitorLevels outLevels);

    [LibraryImport(Lib)]
    internal static partial uint adm_monitor_log_count(AdmMonitorHandle monitor);

    // 返回 1 表示 index 有效并写入各 out;module/message 是 monitor 拥有的 const char*(仅在下次 adm_monitor_* 前有效),勿 free。
    [LibraryImport(Lib)]
    internal static partial int adm_monitor_log_entry(AdmMonitorHandle monitor, uint index, out AdmLogLevel level,
        out IntPtr module, out IntPtr message);

    // ── 头部追踪 shim(libmr_headtrack,CoreMotion / AirPods,macOS-only;build-headtrack.sh 构建)──
    private const string HeadtrackLib = "mr_headtrack";

    // 硬件 + 框架是否支持头部姿态(AirPods 在位)。
    [LibraryImport(HeadtrackLib)]
    internal static partial int mr_headtrack_available();

    // 开始推送姿态四元数(w,x,y,z);cb 在 CoreMotion 后台队列被调用。返回 1 成功。
    // cb 为 NativeAOT 的 [UnmanagedCallersOnly] 静态方法指针。
    [LibraryImport(HeadtrackLib)]
    internal static unsafe partial int mr_headtrack_start(
        delegate* unmanaged[Cdecl]<double, double, double, double, void> cb);

    [LibraryImport(HeadtrackLib)]
    internal static partial void mr_headtrack_stop();
}
