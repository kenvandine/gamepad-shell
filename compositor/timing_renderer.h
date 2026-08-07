/*
 * Gamepad Shell - render()-timestamping renderer wrapper
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#ifndef GAMEPAD_TIMING_RENDERER_H
#define GAMEPAD_TIMING_RENDERER_H

#include <mir/renderer/renderer.h>

#include <memory>

namespace uhs
{
class FrameTimingRecorder;

/**
 * Wraps the real GL renderer purely to timestamp render() calls into a
 * FrameTimingRecorder - every other method, and render()'s own return
 * value, is forwarded to the wrapped renderer completely unchanged. This
 * class must never alter rendering behaviour; the only thing it is allowed
 * to add is one recorder call around the delegate.
 *
 * Constructed via miral::CustomRenderer in main.cpp, which is the one
 * MirAL-stable extension point that reaches this level - see that file's
 * comment for why nothing shallower (a MirAL window-management observer, a
 * Wayland protocol) sees individual composited frames the way this does.
 */
class TimingRenderer : public mir::renderer::Renderer
{
public:
    TimingRenderer(std::unique_ptr<mir::renderer::Renderer> inner, FrameTimingRecorder& recorder);

    void set_viewport(mir::geometry::Rectangle const& rect) override;
    void set_output_transform(glm::mat2 const& transform) override;
    void set_output_filter(MirOutputFilter filter) override;
    auto render(mir::graphics::RenderableList const& renderables) const
        -> std::unique_ptr<mir::graphics::Framebuffer> override;
    void suspend() override;

private:
    std::unique_ptr<mir::renderer::Renderer> const inner;
    FrameTimingRecorder& recorder;
};
}

#endif // GAMEPAD_TIMING_RENDERER_H
