/*
 * Gamepad Shell - always-on frame-time capture
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "frame_timing.h"

#include <algorithm>

gp::FrameTimingRecorder::FrameTimingRecorder(std::size_t capacity) :
    samples_ms(capacity), capacity{capacity}
{
}

void gp::FrameTimingRecorder::record_frame()
{
    // Relaxed: this flag only ever gates whether we bother touching the
    // buffer at all, so no other memory needs to be ordered around it -
    // set_enabled() takes the mutex itself for the state it actually needs
    // to synchronise (have_last_frame_time).
    if (!enabled.load(std::memory_order_relaxed))
        return;

    auto const now = std::chrono::steady_clock::now();

    std::lock_guard<std::mutex> const lock{mutex};

    if (have_last_frame_time)
    {
        auto const delta_ms = std::chrono::duration<double, std::milli>(now - last_frame_time).count();
        samples_ms[next_index] = delta_ms;
        next_index = (next_index + 1) % capacity;
        if (next_index == 0)
            full = true;
    }

    last_frame_time = now;
    have_last_frame_time = true;
}

void gp::FrameTimingRecorder::set_enabled(bool new_enabled)
{
    bool const was_enabled = enabled.exchange(new_enabled);

    if (new_enabled && !was_enabled)
    {
        // Re-enabling: the next frame's interval must not span the gap
        // while capture was off, or it would show up as one enormous,
        // meaningless outlier sample.
        std::lock_guard<std::mutex> const lock{mutex};
        have_last_frame_time = false;
    }
}

auto gp::FrameTimingRecorder::is_enabled() const -> bool
{
    return enabled.load(std::memory_order_relaxed);
}

auto gp::FrameTimingRecorder::snapshot() const -> std::vector<double>
{
    std::lock_guard<std::mutex> const lock{mutex};

    auto const count = full ? capacity : next_index;
    std::vector<double> result;
    result.reserve(count);

    if (full)
    {
        // The oldest sample is the one about to be overwritten next.
        for (std::size_t i = 0; i < capacity; i++)
            result.push_back(samples_ms[(next_index + i) % capacity]);
    }
    else
    {
        for (std::size_t i = 0; i < next_index; i++)
            result.push_back(samples_ms[i]);
    }

    return result;
}

auto gp::FrameTimingRecorder::snapshot_recent(std::size_t max_samples) const -> std::vector<double>
{
    std::lock_guard<std::mutex> const lock{mutex};

    auto const available = full ? capacity : next_index;
    auto const count = std::min(available, max_samples);
    std::vector<double> result;
    result.reserve(count);

    if (count > 0)
    {
        auto const start = (next_index + capacity - count) % capacity;
        for (std::size_t i = 0; i < count; i++)
            result.push_back(samples_ms[(start + i) % capacity]);
    }

    return result;
}

auto gp::compute_stats(std::vector<double> samples_ms) -> FrameTimingStats
{
    FrameTimingStats stats;
    stats.count = samples_ms.size();
    if (samples_ms.empty())
        return stats;

    std::sort(samples_ms.begin(), samples_ms.end());

    double sum = 0;
    for (auto const value : samples_ms)
        sum += value;

    stats.mean_ms = sum / static_cast<double>(samples_ms.size());
    stats.min_ms = samples_ms.front();
    stats.max_ms = samples_ms.back();

    auto const percentile = [&](double fraction)
    {
        auto const index = static_cast<std::size_t>(fraction * static_cast<double>(samples_ms.size() - 1));
        return samples_ms[index];
    };

    stats.p99_ms = percentile(0.99);
    stats.p999_ms = percentile(0.999);

    return stats;
}

auto gp::compute_histogram(std::vector<double> const& samples_ms, double bucket_width_ms, std::size_t bucket_count)
    -> FrameTimingHistogram
{
    FrameTimingHistogram histogram;
    histogram.bucket_width_ms = bucket_width_ms;
    histogram.counts.assign(bucket_count, 0);

    if (bucket_count == 0 || bucket_width_ms <= 0)
        return histogram;

    for (auto const value_ms : samples_ms)
    {
        auto index = static_cast<std::size_t>(value_ms / bucket_width_ms);
        if (index >= bucket_count)
            index = bucket_count - 1; // overflow: everything at/past the last bucket's edge
        histogram.counts[index]++;
    }

    return histogram;
}
