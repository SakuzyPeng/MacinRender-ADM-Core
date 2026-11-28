"""Source-dependent early scattering and late directional impulse responses."""
from concurrent.futures import ProcessPoolExecutor
import math

import numpy as np

import ray_energy as ray


def source_band(task):
    config, room, directions, position, bands, width, bins = task
    # Common random numbers couple measurements across space. Scattering paths
    # and their arrival times still depend on the actual geometry.
    rng = np.random.default_rng(np.random.SeedSequence(config["seed"], spawn_key=(0, bands[0])))
    times, arrival, energy, scattered = ray.trace_source(config, room, position, rng, bands, track_scatter=True)
    direct = position["distance"] / room["speed_of_sound"]
    part = ray.binned(config, room, directions, times, arrival, energy, direct, bands)
    duration = room["early_fade_seconds"][1]
    early = np.zeros((len(directions), len(bands), bins))
    relative = np.maximum(0., times - direct)
    use = scattered & (relative < duration)
    weights = ray.fade(relative[use], room["early_fade_seconds"]) ** 2
    indices = np.minimum((relative[use] / width).astype(int), bins - 1)
    angular = ray.soft_directions(arrival[use], directions, config["direction_kappa"])
    energy = energy[use] * weights[:, None]
    for d, share in enumerate(angular.T):
        for b in range(len(bands)):
            early[d, b] = np.bincount(indices, share * energy[:, b], minlength=bins)
    return part, early, int(use.sum())


def generate(room, late, bands, directions, tool_dir, jobs, spatial_version=2):
    config = ray.validate(late, room)
    points = ray.source_positions(config, room, tool_dir)
    positions = np.asarray([p["point"] for p in points])
    if not 2 <= len(points) <= 64 or any(np.any(np.linalg.norm(positions[:i] - p, axis=1) < 1e-6)
                                         for i, p in enumerate(positions)):
        raise ValueError("The spatial field requires 2..64 distinct physical source positions")
    rate, duration = room["sample_rate"], config["duration_seconds"]
    origin = room["late_predelay_seconds"]
    end = room["early_fade_seconds"][1]
    if origin > room["early_fade_seconds"][0]:
        raise ValueError("Spatial ray field requires late onset at or before the start of the early fade")
    frames = round((origin + duration) * rate)
    shape = (len(points), len(directions))
    if frames > 10 * rate or math.prod(shape) * frames * 4 > 256 * 1024 ** 2:
        raise ValueError("Spatial ray field exceeds the native FIR asset budget")
    fields = np.empty((*shape, frames), dtype="<f4")
    early_fields = np.empty((*shape, round(end * rate)), dtype="<f4")
    groups = ray.scattering_groups(config["materials"]["scattering"])
    early_width = min(.001, config["histogram_seconds"])
    # Version 1 interpolates against every allocated bin, including an empty
    # terminal bin when the historical floating-point quotient rounded up.
    early_bins = math.ceil(end / early_width) if spatial_version == 1 else ray.bin_count_for(end, early_width)
    reports = []
    pool = ProcessPoolExecutor(max_workers=jobs) if jobs > 1 else None
    try:
        for i, point in enumerate(points):
            hist = ray.Histogram(config, room, directions)
            early = np.zeros((len(directions), 8, early_bins))
            early_hits = []
            tasks = [(config, room, directions, point, group, early_width, early_bins) for group in groups]
            for part, scatter, hits in (pool.map(source_band, tasks) if pool else map(source_band, tasks)):
                hist.merge(part)
                early[:, part["bands"]] = scatter
                early_hits.append(hits)
            result = hist.account()
            if result["direction_allocation_relative_error"] > 1e-10:
                raise ValueError("Spatial late direction weights failed to conserve energy")
            result["early_scattered"] = early.sum(axis=(0, 2)).tolist()
            result["early_specular"] = (hist.raw - hist.windowed - early.sum(axis=(0, 2))).tolist()
            late_bins = np.empty_like(hist.energy)
            hits = hist.effective_hits()
            sparse_directions = []
            for b in range(8):
                observed = hist.energy[:, b]
                if not observed.any():
                    late_bins[:, b] = 0.
                    sparse_directions.append(0)
                    continue
                envelope, _, spans = ray.windowed_tail(observed.sum(axis=0), hist.pooled_squares[b],
                                                       hist.width, config["min_hits_per_bin"], borrow_preceding=True,
                                                       spatial_version=spatial_version)
                late_bins[:, b], seams, _ = ray.distribute_directions(
                    observed, hist.squares[:, b], hits[:, b], envelope, spans, config["min_hits_per_bin"],
                    source_prior=True)
                if not np.allclose(late_bins[:, b].sum(axis=0), envelope, rtol=1e-12, atol=1e-20):
                    raise ValueError("Spatial ray field lost energy in angular smoothing")
                sparse_directions.append(int((seams == 0).sum()))
            # All anchors share each branch's band-limited noise carrier.
            # Distinct early/late streams decorrelate the complementary powers.
            def waveform(observed, length, width, start, stream):
                def seed(n):
                    return np.random.default_rng(np.random.SeedSequence(config["seed"], spawn_key=(stream, n)))
                physical = ray.reference_transfer_energy(observed, 1, room["reference_distance"])
                return ray.synthesize(physical, bands, rate, length, width, seed(0),
                                      ultrasonic_rng=seed(1) if rate == 96000 else None,
                                      origin=start, normalize=False, taper=(stream == 1), spatial_version=spatial_version)
            fields[i] = waveform(late_bins, duration, hist.width, origin, 1)
            early_fields[i] = waveform(early, end, early_width, 0., 2)
            reports.append(dict(label=point["label"], point_metres=point["point"], energy=result,
                                early_scattered_hits_by_group=early_hits, late_hits=hist.hits,
                                sparse_directions_by_band=sparse_directions,
                                late_t20_seconds=[ray.decay_times(b.sum(axis=0), hist.width)["t20"]
                                                  for b in late_bins.transpose(1, 0, 2)]))
    finally:
        if pool:
            pool.shutdown()
    # One normalization for all sources preserves their relative levels.
    mean = np.mean(np.einsum("...t,...t->...", fields, fields, dtype=np.float64))
    if not mean > 0:
        raise ValueError("No spatial late energy reached the receiver")
    fields /= np.sqrt(mean)
    summary = dict(sources=len(points), spatial_field_version=spatial_version, resolved=ray.resolved(config),
                   energy={"histogram": np.sum([p["energy"]["histogram"] for p in reports], axis=0).tolist()},
                   positions_sha256=ray.positions_sha256(points))
    return fields, early_fields, positions.tolist(), summary, reports
