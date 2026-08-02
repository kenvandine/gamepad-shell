/*
 * Ubuntu Handheld Shell - render()-timestamping renderer wrapper
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "timing_renderer.h"
#include "frame_timing.h"

// Complete type for mir::graphics::Framebuffer - timing_renderer.h only
// forward-declares it (via mir/renderer/renderer.h), but render()'s local
// `result` unique_ptr needs the full definition for its destructor.
#include <mir/graphics/platform.h>

uhs::TimingRenderer::TimingRenderer(std::unique_ptr<mir::renderer::Renderer> inner, FrameTimingRecorder& recorder) :
    inner{std::move(inner)}, recorder{recorder}
{
}

void uhs::TimingRenderer::set_viewport(mir::geometry::Rectangle const& rect)
{
    inner->set_viewport(rect);
}

void uhs::TimingRenderer::set_output_transform(glm::mat2 const& transform)
{
    inner->set_output_transform(transform);
}

void uhs::TimingRenderer::set_output_filter(MirOutputFilter filter)
{
    inner->set_output_filter(filter);
}

auto uhs::TimingRenderer::render(mir::graphics::RenderableList const& renderables) const
    -> std::unique_ptr<mir::graphics::Framebuffer>
{
    auto result = inner->render(renderables);
    recorder.record_frame();
    return result;
}

void uhs::TimingRenderer::suspend()
{
    inner->suspend();
}
