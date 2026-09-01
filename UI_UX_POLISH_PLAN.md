# **Ubuntu Handheld Shell: UI/UX Specification & Quick Access Overlay Architecture**

This document outlines the design refinements and technical architecture for an Ubuntu-based handheld and console gaming shell. It provides detailed UI/UX recommendations for the primary library and settings views, followed by a comprehensive specification for a real-time Quick Access Menu (QAM) overlay capable of managing power, TDP, display, audio, and controller settings seamlessly during active gameplay.

## **1\. Executive Summary & Design Foundations**

---

The shell targets handheld PCs (e.g., MSI Claw, Steam Deck, ASUS ROG Ally, AYANEO) and controller-driven living-room console experiences running on Ubuntu. Designing for these form factors requires adhering to strict 10-foot UI principles, ergonomic controller navigation, and minimal cognitive load during gameplay transitions.

### **Core Design Principles**

* **Instant Focus Legibility:** Every screen must have an unambiguous, visually prominent focused element with clear visual contrast.  
* **Zero-Dead-End Navigation:** The user must always have an explicit path backwards (via the standard (B) button) and never encounter unmapped controller states.  
* **Bumper-First Hierarchy:** Top-level sub-navigation must be accessible via physical shoulder bumpers (LB / RB or L1 / R1) rather than forcing vertical or horizontal focus traversal through content grids.  
* **Sub-Millisecond Responsiveness:** System overlays and popovers must render instantly over 3D game surfaces without hitching compositor frame presentation.

## **2\. Main Shell & Settings UI/UX Refinements**

---

| Screen / Area | Identified UX Challenge | Recommended Actionable Solution   |
| :---- | :---- | :---- |
| **Library Carousel** | Inconsistent box art aspect ratios (e.g., square vs. vertical posters); focus ring could pop more at viewing distance. | Enforce fixed aspect ratio containers (e.g., standard 2:3 vertical grid or 16:9 landscape cards) with smart letterboxing/cropping. Add a subtle 1.1x scale-up transform with dynamic drop shadow on active selection. |
| **Settings Sub-Navigation** | Switching tabs (About, Network, Bluetooth, Display, Time, Performance) requires traversing upwards with the D-pad/joystick. | Introduce persistent LB / L1 and RB / R1 bumper prompts anchored to the left and right of the tab bar for one-touch tab switching from anywhere in the view. |
| **Settings Layout Density** | Screens like Display, Bluetooth, and Time exhibit wide horizontal stretching and \~70% unused vertical viewport space. | Adopt a Master-Detail two-column layout or constrain content to structured card groups (max-width \~800px) centered on screen with clear group headers. |
| **Bluetooth / Network Lists** | Raw MAC addresses and disconnected devices create visual clutter in flat list format. | Categorize lists into distinct collapsible sections: "Saved & Paired Devices" (top) and "Discovered Devices" (bottom). Replace raw MAC addresses with generic device type icons when names are unresolved. |
| **Performance Tab** | Frame-time histogram is detailed, but HUD position selection lacks spatial feedback. | Add a mini display preview bounding box showing exactly where the OSD/HUD will render on-screen when selecting Top-Left, Top-Right, Bottom-Left, or Bottom-Right. |
| **Text Inputs** | Filter bars (e.g., "Type to filter...") do not display an affordance for gamepad invocation. | Add an explicit controller prompt (e.g., (X) On-Screen Keyboard) to launch the virtual keyboard daemon (such as Squeekboard or Maliit). |

## **3\. Quick Access Menu (QAM) Overlay Architecture**

---

The Quick Access Menu is a low-latency, slide-in overlay accessible during active gameplay via a dedicated hardware button (e.g., Quick Access button, MSI Center key, Xbox guide chord) or a controller combination (Guide \+ (A)).

### **Overlay Layout & Visual Wireframe**

The overlay slides in from the right edge of the screen, occupying 320px–380px of width (roughly 30% of screen width on a 16:9/16:10 display), applying a semi-transparent darkened backdrop with background blur over the paused or active game frame.

\+-------------------------------------------------------------+  
|  Active Game Surface (Dimmed 40% Backdrop)  |  QUICK ACCESS |  
|                                             | \[1\] \[2\] \[3\] \[4\]|  
|                                             \+---------------+  
|                                             | PERFORMANCE   |  
|                                             | TDP Limit:    |  
|                                             |  \< \[ 15 W \] \> |  
|                                             |               |  
|                                             | FPS Cap:      |  
|                                             |  \[30\] \[40\] \[60\]|  
|                                             |               |  
|                                             | Performance HUD|  
|                                             |  ( ) Off (o) On|  
|                                             \+---------------+  
|                                             | QUICK CONTROLS|  
|                                             | Brightness:80%|  
|                                             | Volume:    65%|  
|                                             | Airplane Mode |  
|                                             \+---------------+  
|                                             | (B) Close     |  
\+-------------------------------------------------------------+

### **Core Functional Modules**

1. **Quick Settings Panel (Tab 1):**  
   * **Display Brightness:** Smooth stepped slider (sysfs backlight interface).  
   * **Master Audio & Mixer:** Global volume slider, output sink selection (Speakers, 3.5mm Headset, Bluetooth A2DP), per-application volume ducking.  
   * **Connectivity Toggles:** Wi-Fi On/Off, Bluetooth On/Off, Airplane Mode.  
2. **Performance & Power Tuning (Tab 2):**  
   * **TDP Powercap Limits:** Dynamic wattage control (e.g., 5W to 30W) via Intel RAPL / AMD Energy Driver interfaces.  
   * **Framerate Limiter:** Rapid toggles for dynamic refresh rates / frame limits (e.g., 30 FPS, 40 FPS, 60 FPS, Uncapped) to balance battery life and input latency.  
   * **GPU Clock Scaling:** Manual frequency pinning or automatic power-governor selection.  
   * **On-Screen Display (OSD) HUD Level:** Off, Simple (FPS only), Detailed (FPS, Frame-time graph, CPU/GPU load, Battery discharge rate).  
   * **Fan Profile:** Quiet, Balanced, Maximum Performance.  
3. **Controller & Remapping (Tab 3):**  
   * **Active Profile Selector:** Switch between Gamepad, Desktop Mouse Emulation, and Custom Layouts.  
   * **Stick Deadzone & Gyro Sensitivity:** Quick sliders for real-time aiming calibration.  
4. **Notifications & System State (Tab 4):**  
   * Low battery alerts, controller pairing notifications, game download progress, and thermal throttling warnings.

## **4\. Technical Implementation & System Interop**

---

| Layer / Component | Technology / Protocol | Role & Integration Detail   |
| :---- | :---- | :---- |
| **Compositor & Rendering** | Wayland / Gamescope / Mir layer-shell | Renders the QAM as an exclusive zero-copy overlay plane above the game client without disrupting Vulkan/EGL swapchains. |
| **System Power & Hardware Daemon** | D-Bus / Custom Rust or C++ System Daemon | Interfaces with Linux kernel sysfs nodes (/sys/class/powercap/, /sys/class/backlight/, /sys/class/hwmon/) to adjust TDP and fan curves safely. |
| **Audio Management** | PipeWire & WirePlumber D-Bus API | Enables real-time stream routing, per-app gain adjustments, and Bluetooth profile selection without audio dropouts. |
| **Network & Peripherals** | NetworkManager & BlueZ D-Bus | Manages fast scanning, pairing, and connection status reporting directly from the overlay view. |
| **Virtual Keyboard (OSK)** | Wayland text-input-v3 / Squeekboard | Pops up an ergonomic gamepad-navigable on-screen keyboard whenever a text field receives focus. |

## **5\. Implementation Roadmap & Phased Milestones**

* ---

  **Phase 1: Navigation & Visual Polish (Weeks 1–2)**  
  * Integrate LB / RB bumper navigation across all Settings tabs.  
  * Add persistent (B) Back prompts and controller shortcut helpers to all views.  
  * Refactor settings page layouts into responsive, centered Master-Detail cards.  
* **Phase 2: Quick Access Overlay Foundation (Weeks 3–5)**  
  * Implement Wayland layer-shell overlay window responding to dedicated hardware key/shortcut.  
  * Build slide-in drawer UI with tabbed categories (Quick Settings, Performance, Controller).  
  * Wire up PipeWire and sysfs backlight endpoints for volume and brightness control.  
* **Phase 3: Hardware Power & Performance Integration (Weeks 6–8)**  
  * Implement system daemon for TDP control, fan curves, and battery discharge telemetry.  
  * Integrate dynamic Gamescope / MangoHud OSD controls directly from the Performance drawer.  
  * Add Bluetooth quick-connect panel with resolved device caching.  
* **Phase 4: QA, Profiling & Stress Testing (Weeks 9–10)**  
  * Test frame-pacing stability when opening/closing the overlay during heavy 3D rendering.  
  * Validate wake/suspend cycles and gamepad input reconnection stability across multiple controller types.