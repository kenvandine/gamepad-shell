/*
 * Gamepad Shell - always-on frame-time capture
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#ifndef GAMEPAD_FRAME_TIMING_H
#define GAMEPAD_FRAME_TIMING_H

#include <atomic>
#include <chrono>
#include <cstdint>
#include <mutex>
#include <vector>

namespace gp
{

/**
 * Always-on capture of the compositor's own frame cadence: one sample per
 * composited frame, fed by TimingRenderer wrapping the real GL renderer's
 * render() call (see main.cpp's miral::CustomRenderer wiring). This is the
 * compositor-truth frame-time source the performance-visibility plan calls
 * for - unlike a client-side overlay (MangoHud), it sees every frame
 * regardless of how the running application is packaged, because every
 * client's buffers have to pass through this same render() call to reach
 * the screen at all.
 *
 * Deliberately stores raw millisecond intervals rather than a running
 * histogram, so a reader can bucket however it likes without losing
 * precision - this class's only job is capturing cheaply, never analysing
 * (see compute_stats() below for that).
 *
 * Thread-safety: record_frame() runs on Mir's compositing thread; snapshot()
 * runs on the main-loop thread, from a shell IPC command handler. A single
 * mutex protects the ring buffer. Both operations are short (a handful of
 * instructions for record_frame(), a bounded copy for snapshot()), so
 * contention is not a real concern at any frame rate this device will hit -
 * see the perf-report command's own doc comment in main.cpp for how this
 * was actually checked, not just assumed.
 */
class FrameTimingRecorder
{
public:
    /// Keeps roughly the last `capacity` frames - at 60fps, the default
    /// 3600 is a rolling 60 seconds; at 144fps, about 25 seconds. Fixed at
    /// construction and pre-allocated, so record_frame() never allocates.
    explicit FrameTimingRecorder(std::size_t capacity = 3600);

    /// Call once per composited frame, from the renderer. A no-op, without
    /// even taking the lock, when capture is disabled - see set_enabled().
    /// Records the interval since the previous *enabled* call; the first
    /// call after construction or after being re-enabled only starts the
    /// clock, since there is no prior frame to measure an interval against
    /// yet (re-enabling deliberately does not resume against a stale
    /// timestamp from before the gap).
    void record_frame();

    /// Turns capture on/off, for the "would I rather this not be running at
    /// all" case even though the always-on cost is already negligible (see
    /// this class's own doc comment) - some users may still want the
    /// option. Checked first thing in record_frame(), before the mutex, so
    /// disabling really does mean zero-cost, not just cheap.
    void set_enabled(bool enabled);
    auto is_enabled() const -> bool;

    /// A copy of the frame-time samples currently held, oldest first, in
    /// milliseconds. Safe to call from any thread.
    auto snapshot() const -> std::vector<double>;

    /// A copy of at most `max_samples` most recent frame-time samples held,
    /// oldest first, in milliseconds. Safe to call from any thread.
    auto snapshot_recent(std::size_t max_samples) const -> std::vector<double>;

private:
    std::atomic<bool> enabled{true};
    mutable std::mutex mutex;
    std::vector<double> samples_ms;
    std::size_t const capacity;
    std::size_t next_index = 0;
    bool full = false;
    std::chrono::steady_clock::time_point last_frame_time;
    bool have_last_frame_time = false;
};

/// The numbers a "how competitive is this compositor" report actually
/// needs - mean/min/max plus the 1%/0.1% lows that matter more than the
/// average for judging stutter. p99_ms/p999_ms are the frame-time values at
/// the 99th/99.9th percentile (i.e. the slowest 1%/0.1% of frames were at
/// least this slow) - what the community calls "1% low"/"0.1% low", named
/// here after what is actually computed rather than that ambiguous
/// low/high phrasing.
struct FrameTimingStats
{
    std::size_t count = 0;
    double mean_ms = 0;
    double min_ms = 0;
    double max_ms = 0;
    double p99_ms = 0;
    double p999_ms = 0;
};

/// Pure function, no locking - call after FrameTimingRecorder::snapshot()
/// has already copied the data out, so the mutex is not held while sorting.
auto compute_stats(std::vector<double> samples_ms) -> FrameTimingStats;

/// A fixed-width-bucketed view of the same samples, for "look at the
/// distribution" rather than "look at a few summary numbers" - what the
/// HUD's live graph and the Settings > Performance page's histogram both
/// draw from. counts[i] holds the number of frames in
/// [i * bucket_width_ms, (i + 1) * bucket_width_ms) milliseconds, except
/// the last bucket, which is an overflow catching everything at or past
/// that upper edge (a rare full-second stall should not make every other
/// bucket unreadable by comparison).
struct FrameTimingHistogram
{
    double bucket_width_ms = 0;
    std::vector<std::uint32_t> counts;
};

/// Pure function, no locking - same calling convention as compute_stats().
auto compute_histogram(std::vector<double> const& samples_ms, double bucket_width_ms, std::size_t bucket_count)
    -> FrameTimingHistogram;

}

#endif // GAMEPAD_FRAME_TIMING_H
