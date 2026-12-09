using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Text.Json.Nodes;
using System.Threading;
using System.Threading.Tasks;
using MacinRender.Gui.Interop;
using MacinRender.Gui.Models;
using MacinRender.Gui.Services;
using MacinRender.Gui.ViewModels;

namespace MacinRender.Gui;

/// <summary>
/// headless 桥接层自检(不进 UI):验证 dylib 加载 + P/Invoke + UTF-8 字符串 + 释放链路,
/// 给出 wav 路径时再跑一次真实渲染,验证结构化进度回调 + 取消桥 + result 读取。
///   dotnet run -c Release --project gui/MacinRender.Gui -- --selftest [adm.wav]
/// </summary>
internal static class SelfTest
{
    private static bool VerifyExtentPreview()
    {
        var polar = new InspectObjectBlock { Width = 30, Height = 200, Depth = 0.8 };
        var cartesian = new InspectObjectBlock
        {
            Position = new InspectPosition { Cartesian = true }, Width = 0.8, Height = 0.6, Depth = 0.8,
        };
        // Mixed blocks must be clamped individually before forming the displayed interval.
        var cases = new (InspectObjectBlock[] Blocks, double Scale, string[] Expected)[]
        {
            ([polar], 0.5, ["15", "100", "0.4"]),
            ([polar], 4, ["120", "360", "1"]),
            ([cartesian], 4, ["1", "1", "1"]),
            ([polar, cartesian], 0.5, ["0.4–15", "0.3–100", "0.4"]),
            ([new InspectObjectBlock { Width = 0.1, Height = 0.2 }, cartesian], 4, ["0.4–1", "0.8–1", "0–1"]),
        };
        foreach (var (blocks, scale, expected) in cases)
        {
            var item = SemanticObjectItem.From(new InspectObject
            {
                Id = "AO_EXTENT_PROBE", Name = "Extent", Tracks = [new InspectTrack { ObjectBlocks = [.. blocks] }],
            });
            var row = SemanticRow.BuildRows([item]).Single();
            row.Extent.Width.Enabled = true;
            row.Extent.Width.Value = scale;
            var actual = new[] { row.Extent.Width.EffectiveText, row.Extent.Height.EffectiveText, row.Extent.Depth.EffectiveText };
            var rule = row.BuildRules().Single()["extent"] as JsonObject;
            var live = row.BuildLiveOverrides().Single();
            if (!actual.SequenceEqual(expected) || rule is null || rule["scale"]?.GetValue<double>() != scale ||
                rule.ContainsKey("max") || live.ExtentWidthScale != scale || live.ExtentHeightScale != scale ||
                live.ExtentDepthScale != scale)
            {
                Console.Error.WriteLine($"[失败] extent 生效值或 policy/live 投影错误: {string.Join('/', actual)}");
                return false;
            }
        }
        Console.WriteLine("语义 extent:polar/Cartesian/mixed 生效值与 policy/live 投影 OK");
        return true;
    }

    public static async Task<int> Run(string? inputWav)
    {
        Console.WriteLine("== 麦渲峰桥接层自检 ==");

        try
        {
            Console.WriteLine(
                $"C ABI 版本: v{NativeMethods.adm_api_version_major()}." +
                $"{NativeMethods.adm_api_version_minor()}.{NativeMethods.adm_api_version_patch()}");
        }
        catch (DllNotFoundException ex)
        {
            Console.Error.WriteLine($"[失败] 找不到 libmradm_capi —— 先跑 gui/copy-native.sh。{ex.Message}");
            return 2;
        }

        using var ctx = NativeMethods.adm_create_context();
        if (ctx.IsInvalid)
        {
            Console.Error.WriteLine("[失败] adm_create_context 返回 NULL");
            return 3;
        }

        // 查询链路:JSON-out + adm_free_string。
        var rc = NativeMethods.adm_output_formats_json(ctx, out var jsonPtr);
        if (rc == AdmErrorCode.Ok && jsonPtr != IntPtr.Zero)
        {
            string json = Marshal.PtrToStringUTF8(jsonPtr) ?? string.Empty;
            NativeMethods.adm_free_string(jsonPtr);
            Console.WriteLine($"output_formats_json: {json.Length} 字符");
            Console.WriteLine("  " + (json.Length > 280 ? json[..280] + "…" : json));
        }
        else
        {
            Console.Error.WriteLine($"[失败] adm_output_formats_json: {rc}");
            return 4;
        }

        // 模型构建验证:support-matrix → OutputModel(GUI 启动走同一路径)。
        SupportMatrixDoc? matrix;
        try
        {
            matrix = AdmQueries.LoadSupportMatrix(ctx);
        }
        catch (EntryPointNotFoundException ex)
        {
            Console.Error.WriteLine($"[失败] libmradm_capi 缺少 adm_render_support_matrix_json: {ex.Message}");
            return 7;
        }

        if (matrix is null)
        {
            Console.Error.WriteLine("[失败] adm_render_support_matrix_json 未返回有效矩阵");
            return 7;
        }

        OutputModel.Initialize(matrix);
        if (!OutputModel.BackendById.TryGetValue("triple-balance", out var tripleBalance) ||
            tripleBalance.Renderer != AdmRenderer.TripleBalance || tripleBalance.Name != "Triple Balance" ||
            !tripleBalance.LayoutIds.OrderBy(id => id).SequenceEqual(new[] { "22.2", "7.1.4", "8.1.4.4", "9.1.6" }))
        {
            Console.Error.WriteLine("[失败] Triple Balance 后端选择或布局映射错误");
            return 1;
        }
        Console.WriteLine($"backends({OutputModel.Backends.Count}):");
        foreach (var b in OutputModel.Backends.Where(b => b.Id != "automatic"))
        {
            Console.WriteLine($"  {b.Id} \"{b.Name}\" (renderer={b.Renderer}):");
            foreach (var lid in b.LayoutIds)
            {
                var l = OutputModel.LayoutById[lid];
                Console.WriteLine($"      [{lid}] \"{l.Name}\" {l.Channels}ch height={l.HasHeight}");
            }
        }
        Console.WriteLine($"codecs: {string.Join(", ", OutputModel.Codecs.Select(c => $"{c.Id}={(c.Available ? "on" : "off")}"))}");
        Console.WriteLine($"features: apac={OutputModel.ApacAvailable} iamf={OutputModel.IamfAvailable} sofa={OutputModel.SofaAvailable}");

        // capabilities 同时驱动语义能力提示与系统空间音频布局下拉。
        var capabilities = AdmQueries.LoadCapabilities(ctx);
        OutputModel.InitializeCapabilities(capabilities);
        var dMode = OutputModel.TripleBalanceModes.FirstOrDefault(m => m.Mode == AdmTripleBalanceMode.D);
        if (dMode is null || dMode.Id != "d" || dMode.Name != "D mode" ||
            !dMode.LayoutIds.SequenceEqual(new[] { "9.1.6", "9+10+3", "8.1.4.4" }) ||
            !dMode.SampleRates.SequenceEqual(new[] { 48000 }))
        {
            Console.Error.WriteLine("[失败] Triple Balance D mode 能力未正确传入界面");
            return 1;
        }
        using (var modeOptions = NativeMethods.adm_create_render_options())
        {
            if (NativeMethods.adm_render_options_set_triple_balance_mode(modeOptions, AdmTripleBalanceMode.D) !=
                AdmErrorCode.Ok)
            {
                Console.Error.WriteLine("[失败] D mode 设置未通过 C ABI");
                return 1;
            }
        }
        Console.WriteLine($"系统空间音频布局({OutputModel.SystemSpatialLayouts.Count}): [{string.Join(", ", OutputModel.SystemSpatialLayouts)}]");

        var tripleMonitorLayouts = OutputModel.SystemSpatialLayoutsFor(AdmRenderer.TripleBalance)
            .Select(layout => layout.Id).OrderBy(id => id).ToArray();
        var expectedTripleLayouts = new[] { "7.1.4", "9.1.6", "22.2", "8.1.4.4" }
            .Intersect(OutputModel.SystemSpatialLayouts).OrderBy(id => id).ToArray();
        if (!tripleMonitorLayouts.SequenceEqual(expectedTripleLayouts))
        {
            Console.Error.WriteLine("[失败] Triple Balance 监听布局没有按设备与后端能力求交集");
            return 1;
        }

        bool diffuseCapabilitiesOk = OutputModel.SupportsDiffuse(AdmRenderer.Ear) &&
                                     !OutputModel.SupportsDiffuse(AdmRenderer.Saf) &&
                                     OutputModel.SupportsDiffuse(AdmRenderer.Hoa) &&
                                     OutputModel.SupportsDiffuse(AdmRenderer.SafBinaural);
        if (capabilities?.Backends.Any(b => b.Renderer == "apple") == true)
        {
            diffuseCapabilitiesOk &= !OutputModel.SupportsDiffuse(AdmRenderer.Apple);
        }
        if (!diffuseCapabilitiesOk)
        {
            Console.Error.WriteLine("[失败] capabilities diffuse 支持映射与 core 声明不一致");
            return 1;
        }

        // 多声道电平表的逐声道标签 = adm_layouts_json 的 CoreAudio 顺序(监听实际输出顺序)。
        OutputModel.InitializeLayoutOrders(AdmQueries.LoadLayouts(ctx));
        foreach (var layout in OutputModel.SystemSpatialLayouts)
        {
            var labels = OutputModel.ChannelLabelsFor(layout);
            Console.WriteLine($"  声道标签 {layout}({labels.Count}): [{string.Join(" ", labels)}]");
        }

        Console.WriteLine("联动链抽查 (后端 → 编码器 → 该编码器支持的布局):");
        void Chain(string backendId)
        {
            var backend = OutputModel.BackendById[backendId];
            foreach (var c in OutputModel.Codecs.Where(c => OutputModel.IsCodecSupportedByBackend(backend, c.Id)))
            {
                var lays = backend.LayoutIds.Where(l => OutputModel.IsCodecSupported(backendId, l, c.Id));
                Console.WriteLine($"  {backendId}/{c.Id} → [{string.Join(", ", lays)}]");
            }
        }

        Chain("ear");
        Chain("saf-binaural");

        // v1.30:GUI 托管枚举 + P/Invoke setter，以及「仅 22.2 透传」的客户端门控。
        try
        {
            using var lfeOpts = NativeMethods.adm_create_render_options();
            var directRc = NativeMethods.adm_render_options_set_lfe_routing_mode(lfeOpts, AdmLfeRoutingMode.Direct);
            var splitRc = NativeMethods.adm_render_options_set_lfe_routing_mode(lfeOpts, AdmLfeRoutingMode.SplitPower);
            var split22 = new RenderSettings
                { Layout = "22.2", LfeRoutingMode = AdmLfeRoutingMode.SplitPower }.EffectiveLfeRoutingMode;
            var split71 = new RenderSettings
                { Layout = "7.1.4", LfeRoutingMode = AdmLfeRoutingMode.SplitPower }.EffectiveLfeRoutingMode;
            if (directRc != AdmErrorCode.Ok || splitRc != AdmErrorCode.Ok ||
                split22 != AdmLfeRoutingMode.SplitPower || split71 != AdmLfeRoutingMode.Direct)
            {
                Console.Error.WriteLine("[失败] 22.2 LFE GUI 路由映射与 C ABI v1.30 契约不一致");
                return 12;
            }
            Console.WriteLine("22.2 LFE 路由:direct/split-power P/Invoke + 布局门控 OK");
        }
        catch (EntryPointNotFoundException ex)
        {
            Console.Error.WriteLine($"[失败] libmradm_capi 缺少 v1.30 LFE 路由入口: {ex.Message}");
            return 12;
        }

        // v1.31:两套输出扬声器几何的托管枚举与 P/Invoke setter。
        try
        {
            using var geometryOpts = NativeMethods.adm_create_render_options();
            var standardRc = NativeMethods.adm_render_options_set_speaker_geometry(
                geometryOpts, AdmSpeakerGeometry.Standard);
            var appleRc = NativeMethods.adm_render_options_set_speaker_geometry(
                geometryOpts, AdmSpeakerGeometry.Apple);
            if (standardRc != AdmErrorCode.Ok || appleRc != AdmErrorCode.Ok)
            {
                Console.Error.WriteLine("[失败] 扬声器几何 GUI 映射与 C ABI v1.31 契约不一致");
                return 13;
            }
            foreach (var preset in new[] { AdmSpeakerGeometry.WindowsSpatialOff, AdmSpeakerGeometry.WindowsSonic,
                         AdmSpeakerGeometry.DolbyAtmosHeadphones, AdmSpeakerGeometry.DtsHeadphoneX })
            {
                var directionSettings = new RenderSettings { Renderer = AdmRenderer.Ear, Layout = "7.1.4", SpeakerGeometry = preset };
                if (AdmRenderService.ApplySettings(geometryOpts, directionSettings) is { } error)
                {
                    Console.Error.WriteLine(error.Message);
                    return 13;
                }
            }
            var profile = Path.GetTempFileName();
            try
            {
                var geometrySettings = new RenderSettings { Layout = "5.1", SpeakerGeometryFile = profile };
                File.WriteAllText(profile, """
                    {"schema":"mradm.speaker-geometry.v1","output_layout":"5.1",
                     "speakers":[{"label":"M+030","azimuth":35,"elevation":0}]}
                    """);
                if (AdmRenderService.ApplySettings(geometryOpts, geometrySettings) is { } failure)
                {
                    Console.Error.WriteLine(failure.Message);
                    return 13;
                }
                var triple = geometrySettings with { Renderer = AdmRenderer.TripleBalance, Layout = "7.1.4" };
                File.WriteAllText(profile, """
                    {"schema":"mradm.speaker-geometry.v1","output_layout":"7.1.4",
                     "speakers":[{"label":"M+090","azimuth":110,"elevation":0}]}
                    """);
                if (AdmRenderService.ApplySettings(geometryOpts, triple) is { } tripleFailure)
                {
                    Console.Error.WriteLine(tripleFailure.Message);
                    return 13;
                }
                File.WriteAllText(profile, "{}");
                if (AdmRenderService.ApplySettings(geometryOpts, geometrySettings) is not
                    { Code: AdmErrorCode.InvalidArgument, Message.Length: > 0 })
                {
                    Console.Error.WriteLine("[失败] GUI 未报告扬声器坐标文件错误");
                    return 13;
                }
            }
            finally
            {
                File.Delete(profile);
            }
            Console.WriteLine("扬声器几何 standard / apple / 四套 Windows 预设 / JSON 均已验证");
        }
        catch (EntryPointNotFoundException ex)
        {
            Console.Error.WriteLine($"[失败] libmradm_capi 缺少扬声器几何入口: {ex.Message}");
            return 13;
        }

        // v1.32:DirectSpeakers label/position 路由的托管枚举与 P/Invoke setter。
        try
        {
            using var routingOpts = NativeMethods.adm_create_render_options();
            var automaticRc = NativeMethods.adm_render_options_set_direct_speakers_routing_mode(
                routingOpts, AdmDirectSpeakersRoutingMode.Automatic);
            var labelRc = NativeMethods.adm_render_options_set_direct_speakers_routing_mode(
                routingOpts, AdmDirectSpeakersRoutingMode.Label);
            var positionRc = NativeMethods.adm_render_options_set_direct_speakers_routing_mode(
                routingOpts, AdmDirectSpeakersRoutingMode.Position);
            if (automaticRc != AdmErrorCode.Ok || labelRc != AdmErrorCode.Ok || positionRc != AdmErrorCode.Ok)
            {
                Console.Error.WriteLine("[失败] DirectSpeakers GUI 路由映射与 C ABI v1.32 契约不一致");
                return 14;
            }
            Console.WriteLine("DirectSpeakers 路由:auto/label/position P/Invoke OK");
        }
        catch (EntryPointNotFoundException ex)
        {
            Console.Error.WriteLine($"[失败] libmradm_capi 缺少 v1.32 DirectSpeakers 路由入口: {ex.Message}");
            return 14;
        }

        // 监听入口可解析性(即使没给 wav 也跑):bogus 路径应得到干净错误码,而非
        // EntryPointNotFound / 崩溃 —— 验证 v1.15–v1.17 的 adm_monitor_* 符号确实在 dylib 里。
        try
        {
            using var probeOpts = NativeMethods.adm_create_render_options();
            var probeRc = NativeMethods.adm_create_monitor_ex(ctx, "/nonexistent.wav", probeOpts, null, out var probeMon);
            // v1.22:听者朝向入口可解析性(probeMon 无效 → 句柄按 null 编入,C 端返回干净错误码)。
            var orientRc = NativeMethods.adm_monitor_set_listener_orientation(probeMon, 0.0f, 0.0f, 0.0f);
            probeMon.Dispose();
            Console.WriteLine($"adm_monitor_* 入口可解析(create_monitor_ex bogus → {probeRc}, set_listener_orientation → {orientRc})");

            // v1.21 输出设备枚举(独立 context;返回 JSON 数组,可能为空)。
            var devices = MonitorService.ListOutputDevices();
            string defName = "?";
            foreach (var d in devices)
            {
                if (d.IsDefault)
                {
                    defName = d.Name;
                    break;
                }
            }

            Console.WriteLine($"输出设备枚举:{devices.Count} 个" + (devices.Count > 0 ? $"(默认:{defName})" : ""));
        }
        catch (EntryPointNotFoundException ex)
        {
            Console.Error.WriteLine($"[失败] libmradm_capi 缺少 adm_monitor_* 入口(dylib 落后于 v1.21?): {ex.Message}");
            return 10;
        }

        // 头部追踪 shim(libmr_headtrack / CoreMotion):入口可解析 + 可用性探测(dylib 缺失 → 不可用,
        // 不报错,手操转头不依赖它)。真正取数据还需 .app bundle + NSMotionUsageDescription + 授权。
        bool airpods = Services.HeadTracking.AirPodsMotionSource.IsAvailable();
        Console.WriteLine($"头部追踪 shim:AirPods {(airpods ? "可用(硬件在位)" : "不可用(无硬件 / 未打包 / shim 未构建)")}");

        // -inf 静音档不依赖输入文件：验证 UI 文本解析、policy 投影和 live override 三条路径。
        var muteProbeItem = new SemanticObjectItem
        {
            Id = "AO_MUTE_PROBE",
            Name = "Mute Probe",
            DisplayName = "Mute Probe",
            GainRange = new DimRange(1.0, 1.0),
        };
        var muteProbeRow = SemanticRow.BuildRows([muteProbeItem])[0];
        muteProbeRow.GainDb.ValueEntry = "-inf";
        var muteProbeRule = muteProbeRow.BuildRules().Single();
        var muteProbeGain = muteProbeRule["gain"] as JsonObject;
        var muteProbeLive = muteProbeRow.BuildLiveOverrides().Single();
        if (!muteProbeRow.GainDb.IsMuted || muteProbeRow.GainDb.ValueEntry != "-inf" ||
            muteProbeGain?["mute"]?.GetValue<bool>() != true || !muteProbeLive.Mute)
        {
            Console.Error.WriteLine("[失败] -inf 未投影为 policy/live mute");
            return 11;
        }
        Console.WriteLine("语义 gain -inf:policy/live mute OK");

        if (!VerifyExtentPreview())
        {
            return 11;
        }

        // v1.33 interop tail layout: valid follows the reserved padding guard and is
        // included in the managed struct passed to adm_monitor_set_overrides.
        int reservedV133Offset = Marshal.OffsetOf<AdmMonitorOverride>(nameof(AdmMonitorOverride.ReservedV133)).ToInt32();
        int headLockedValidOffset = Marshal.OffsetOf<AdmMonitorOverride>(nameof(AdmMonitorOverride.HeadLockedValid)).ToInt32();
        if (headLockedValidOffset != reservedV133Offset + sizeof(uint) ||
            Marshal.SizeOf<AdmMonitorOverride>() < headLockedValidOffset + sizeof(int))
        {
            Console.Error.WriteLine("[失败] C# adm_monitor_override_t v1.33 尾部布局不匹配");
            return 15;
        }

        // 三态聚合：同一对象跨时间 block 混合时为 null；仅 gain 的实时覆盖必须继续继承 ADM。
        var mixedInspect = new InspectObject
        {
            Id = "AO_HEAD_MIXED",
            Name = "Head Mixed",
            Gain = 1.0,
            HeadLocked = false,
            Tracks =
            [
                new InspectTrack
                {
                    ObjectBlocks =
                    [
                        new InspectObjectBlock { HeadLocked = false },
                        new InspectObjectBlock { HeadLocked = true },
                    ],
                },
            ],
        };
        var mixedItem = SemanticObjectItem.From(mixedInspect);
        var mixedRow = SemanticRow.BuildRows([mixedItem]).Single();
        mixedRow.GainDb.Enabled = true;
        var gainOnlyHead = mixedRow.BuildLiveOverrides().Single().HeadLocked;
        mixedRow.GainDb.Reset();
        if (mixedRow.HeadTrackParticipate is not null || gainOnlyHead is not null || mixedRow.HasOverride)
        {
            Console.Error.WriteLine("[失败] headLocked 时间块三态聚合或 gain-only 继承 ADM 失败");
            return 15;
        }

        // 用户从混合态点成“场景相对”后，导出 policy 与 live override 都显式投影 false；Reset 回源混合态。
        mixedRow.HeadTrackParticipate = true;
        var mixedHeadRule = mixedRow.BuildRules().Single();
        var mixedHeadLive = mixedRow.BuildLiveOverrides().Single();
        if (!mixedRow.HasOverride || mixedHeadRule["head_locked"]?.GetValue<bool>() != false ||
            mixedHeadLive.HeadLocked != false)
        {
            Console.Error.WriteLine("[失败] headLocked 三态未统一投影到 policy/live");
            return 15;
        }
        mixedRow.ResetAll();
        if (mixedRow.HeadTrackParticipate is not null || mixedRow.HasOverride || mixedRow.BuildRules().Any() ||
            mixedRow.BuildLiveOverrides().Any())
        {
            Console.Error.WriteLine("[失败] headLocked Reset 未恢复源混合态");
            return 15;
        }

        // DirectSpeakers 聚合同一声道的全部时间 block，并按 speaker_label 同时投影导出/实时规则。
        var bedInspect = new InspectObject
        {
            Id = "AO_BED_HEAD_MIXED",
            Name = "Bed Head Mixed",
            Gain = 1.0,
            Tracks =
            [
                new InspectTrack
                {
                    DsBlocks =
                    [
                        new InspectDsBlock
                            { SpeakerLabels = ["M+000"], HasPosition = true, HeadLocked = false },
                        new InspectDsBlock
                            { SpeakerLabels = ["M+000"], HasPosition = true, HeadLocked = true },
                    ],
                },
            ],
        };
        var bedRow = SemanticRow.BuildRows([SemanticObjectItem.From(bedInspect, isBed: true)]).Single();
        var bedChannel = bedRow.BedChannels.Single();
        if (bedChannel.HeadTrackParticipate is not null)
        {
            Console.Error.WriteLine("[失败] DirectSpeakers 时间块三态聚合失败");
            return 15;
        }
        bedChannel.HeadTrackParticipate = false;
        var bedRule = bedRow.BuildRules().Single()["direct_speakers"] as JsonObject;
        var bedLive = bedRow.BuildLiveOverrides().Single();
        if (bedRule?["head_locked"]?.GetValue<bool>() != true || bedLive.HeadLocked != true ||
            bedLive.SpeakerLabel != "M+000")
        {
            Console.Error.WriteLine("[失败] DirectSpeakers headLocked policy/live 声道投影失败");
            return 15;
        }
        bedRow.ResetAll();
        if (bedChannel.HeadTrackParticipate is not null || bedRow.HasOverride)
        {
            Console.Error.WriteLine("[失败] DirectSpeakers headLocked Reset 未恢复源混合态");
            return 15;
        }
        Console.WriteLine("ADM headLocked:三态聚合 / Reset / policy+live 投影 / C# ABI v1.33 OK");

        if (string.IsNullOrEmpty(inputWav))
        {
            Console.WriteLine("(未给 wav,跳过真实渲染。加载/查询/监听入口链路 OK。)");
            return 0;
        }

        if (!File.Exists(inputWav))
        {
            Console.Error.WriteLine($"[失败] 输入不存在: {inputWav}");
            return 5;
        }

        // 语义编辑路径(#13):inspect → 对象 + 听感维度当前值;策略模板可达性(#14 当前值权威源)。
        var inspectDoc = SemanticInspect.Parse(AdmQueries.FetchInspectJson(ctx, inputWav));
        if (inspectDoc is null)
        {
            Console.Error.WriteLine("[失败] adm_inspect_file_json / 解析失败");
            return 8;
        }

        Console.WriteLine($"语义 inspect: {inspectDoc.Objects.Count} 个对象");
        // 主前缀剥离(B):检测多数对象共享的前缀,展示名剥掉它(全名进 tooltip)。
        var allNames = inspectDoc.Objects.Where(o => !string.IsNullOrEmpty(o.Name)).Select(o => o.Name).ToList();
        var commonPrefix = ObjectNaming.DetectCommonPrefix(allNames);
        Console.WriteLine($"主前缀: \"{commonPrefix}\"");
        foreach (var o in inspectDoc.Objects.Take(4))
        {
            var item = SemanticObjectItem.From(o, commonPrefix);
            Console.WriteLine($"  展示名 \"{item.DisplayName}\"  (全名 \"{o.Name}\")");
        }

        var tmpl = AdmQueries.FetchPolicyTemplateJson(ctx, inputWav);
        Console.WriteLine($"policy_template_json: {(tmpl is null ? "null" : tmpl.Length + " 字符")}");

        // 语义编辑器(#14):构造覆盖 → 拼 policy JSON → 喂核心校验可解析(相对变换:× scale / dB)。
        if (inspectDoc.Objects.Count > 0)
        {
            var editItems = new List<SemanticObjectItem>();
            foreach (var o in inspectDoc.Objects)
            {
                editItems.Add(SemanticObjectItem.From(o, commonPrefix));
            }

            var rows = SemanticRow.BuildRows(editItems);
            Console.WriteLine($"分组: {editItems.Count} 对象 → {rows.Count} 行(L/R 配对)");
            // 取第一个 L/R 对(没有则取第一行),设覆盖,看行覆盖按成员展开成几条规则。
            var editRow = rows.FirstOrDefault(r => r.Members.Count == 2) ?? rows[0];
            editRow.DiffuseScale.Enabled = true;
            editRow.DiffuseScale.Value = 0.5;
            editRow.GainDb.Enabled = true;
            editRow.GainDb.Value = -3.0;
            var ruleNodes = new List<JsonNode?>();
            foreach (var r in editRow.BuildRules())
            {
                ruleNodes.Add(r);
            }

            var policy = new JsonObject
            {
                ["schema"] = "mradm.semantic-policy.v1",
                ["objects"] = new JsonArray(ruleNodes.ToArray()),
            }.ToJsonString();
            Console.WriteLine($"编辑行 \"{editRow.DisplayName}\" ({editRow.Members.Count} 成员) → policy: {policy}");

            using var policyOpts = NativeMethods.adm_create_render_options();
            NativeMethods.adm_render_options_set_renderer(policyOpts, AdmRenderer.Binaural);
            NativeMethods.adm_render_options_set_output_layout(policyOpts, "binaural");
            // setter 只保存字符串(malformed JSON 不在此诊断,见 c_api.h);Ok 仅证明 P/Invoke 可调。
            var setRc = NativeMethods.adm_render_options_set_semantic_policy_json(policyOpts, policy);
            Console.WriteLine($"set_semantic_policy_json(仅保存字符串): {setRc}");

            // 真验解析:create_preview_session 在创建时 import + apply 该 policy,JSON 解析/校验错误在此暴露。
            var psRc = NativeMethods.adm_create_preview_session(ctx, inputWav, policyOpts, out var session);
            using (session)
            {
                Console.WriteLine($"create_preview_session(应用 policy,真验解析): {psRc}");
                if (psRc != AdmErrorCode.Ok)
                {
                    Console.Error.WriteLine("[失败] 编辑器拼出的 policy JSON 在 preview session 创建时被核心拒绝");
                    return 9;
                }
            }
        }

        // 实时监听桥接(v1.15–v1.17):create → 轮询 status/levels/logs → 覆盖 → 热切换 → stop。
        // headless/CI 无音频设备时 create 会失败,容忍跳过(契约同 c_api 监听测试)。
        Console.WriteLine("实时监听桥接:");
        using (var monitor = new MonitorService())
        {
            var startRc = monitor.Start(inputWav,
                new RenderSettings { Renderer = AdmRenderer.SafBinaural, Layout = "binaural" });
            if (startRc != AdmErrorCode.Ok)
            {
                Console.WriteLine($"  create_monitor={startRc}(可能无音频设备,跳过监听断言)");
            }
            else
            {
                monitor.Play();
                Thread.Sleep(120);
                var st = monitor.GetStatus();
                Console.WriteLine($"  status: state={st?.State} playhead={st?.PlayheadFrames} " +
                                  $"ringFill={st?.RingFill:P0} ended={st?.Ended} failed={st?.Failed}");
                var lv = monitor.GetLevels(8);
                var peak0 = lv is { Peak.Count: > 0 } ? lv.Peak[0].ToString("F4") : "—";
                Console.WriteLine($"  levels: {lv?.Peak.Count ?? 0} 声道  peak[0]={peak0}");

                if (inspectDoc.Objects.Count > 0 && !string.IsNullOrEmpty(inspectDoc.Objects[0].Id))
                {
                    var oid = inspectDoc.Objects[0].Id;
                    var ovRc = monitor.SetOverrides([new MonitorOverride(oid, GainDb: -6.0f)], revision: 1);
                    Console.WriteLine($"  set_overrides({oid} -6 dB)={ovRc}");
                }

                // 热切换到 Apple binaural(同声道数);Apple 不可用时返回 unsupported,容忍。
                var swRc = monitor.SwitchBackend(
                    new RenderSettings { Renderer = AdmRenderer.Apple, Layout = "binaural" });
                Console.WriteLine($"  switch_backend(apple/binaural)={swRc}");

                monitor.Pause();
                var monLogs = new List<RenderLogEntry>();
                monitor.ReadLogs(0, monLogs);
                Console.WriteLine($"  日志: {monLogs.Count} 条");
            }
        }

        string outPath = Path.Combine(Path.GetTempPath(), "mradm_selftest.flac");
        var counter = new CountingProgress();
        var settings = new RenderSettings { Renderer = AdmRenderer.Binaural, Layout = "binaural" };

        Console.WriteLine($"渲染: {inputWav} → {outPath} (binaural/FLAC)");
        var svc = new AdmRenderService();
        var outcome = await svc.RenderAsync(inputWav, outPath, settings, counter, CancellationToken.None);

        Console.WriteLine($"进度回调命中: {counter.Count} 次 (最后 {counter.Last?.OverallFraction:P0} " +
                          $"@ {counter.Last?.Stage}/{counter.Last?.Operation})");
        Console.WriteLine($"结果: success={outcome.Success} code={outcome.ErrorCode} \"{outcome.Message}\"");
        Console.WriteLine($"  输出: {outcome.OutputPath}");
        Console.WriteLine($"  响度: {(outcome.LoudnessLufs is { } lu ? $"{lu:F1} LUFS" : "—")}  " +
                          $"峰值: {(outcome.PeakDbtp is { } pk ? $"{pk:F1} dBTP" : "—")}");
        Console.WriteLine($"  日志: {outcome.Logs.Count} 条");
        foreach (var log in outcome.Logs)
        {
            Console.WriteLine($"    [{log.Level}] {log.Module}: {log.Message}");
        }

        if (outcome.Success && outcome.OutputPath is { } path && File.Exists(path))
        {
            Console.WriteLine($"  文件大小: {new FileInfo(path).Length} 字节 ✓");
            return 0;
        }

        return outcome.Success ? 0 : 6;
    }

    private sealed class CountingProgress : IProgress<RenderProgress>
    {
        public int Count { get; private set; }
        public RenderProgress? Last { get; private set; }

        public void Report(RenderProgress value)
        {
            Count++;
            Last = value;
        }
    }
}
