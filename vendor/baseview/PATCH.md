# baseview 0.4.2 — local macOS 12 patch

Upstream baseview 0.4.2 drives the macOS view with `CADisplayLink`:

```rust
self.displayLinkWithTarget_selector(self, sel![displayLinkFired:])
```

`-[NSView displayLinkWithTarget:selector:]` is a macOS 14 API. On macOS 12.7.6
it raises an unrecognized-selector exception at editor creation, before the
first frame.

This vendored copy replaces that path with a 60 Hz `NSTimer` frame loop in
`src/platform/macos/view.rs`:

- `frame_view: OnceCell<Weak<View<BaseviewView>>>` is set after view creation;
- `set_next_frame_needed(true)` schedules a repeating `NSTimer` (1/60 s);
- `set_next_frame_needed(false)` and `BaseviewView::close` invalidate it;
- the timer block calls `BaseviewView::trigger_frame`.

The `ViewImpl::display_link_fired` trait method is retained (unused) so the
rest of baseview still compiles. Linux and Windows code paths are untouched.
This is only active on macOS; the patch is applied through
`[patch.crates-io] baseview = { path = "vendor/baseview" }`.
