/*
 * Ubuntu Handheld Shell - always-on frame-time capture
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "frame_timing.h"

#include <algorithm>

uhs::FrameTimingRecorder::FrameTimingRecorder(std::size_t capacity) :
    samples_ms(capacity), capacity{capacity}
{
}

void uhs::FrameTimingRecorder::record_frame()
{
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

auto uhs::FrameTimingRecorder::snapshot() const -> std::vector<double>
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

auto uhs::compute_stats(std::vector<double> samples_ms) -> FrameTimingStats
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
