/*
 * Ubuntu Handheld Shell - always-on frame-time capture
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#ifndef UHS_FRAME_TIMING_H
#define UHS_FRAME_TIMING_H

#include <chrono>
#include <mutex>
#include <vector>

namespace uhs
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

    /// Call once per composited frame, from the renderer. Records the
    /// interval since the previous call; the very first call after
    /// construction only starts the clock, since there is no prior frame to
    /// measure an interval against yet.
    void record_frame();

    /// A copy of the frame-time samples currently held, oldest first, in
    /// milliseconds. Safe to call from any thread.
    auto snapshot() const -> std::vector<double>;

private:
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

}

#endif // UHS_FRAME_TIMING_H
