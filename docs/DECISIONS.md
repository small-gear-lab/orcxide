# Decisions

## D1: GPUI through `gpui-kit`, Wayland only for now

- The one dependency is [`gpui-kit`](https://crates.io/crates/gpui-kit) 1.1.0, which pins matching versions of `gpui`
  (0.3.0), `gpui_platform` and the component library `gpui-component`. The components (text input, later the dock layout
  and lists) are what we would otherwise write ourselves.
- Its default features are off, to leave out `x11`: Wayland is the first-class platform, and X11 comes with the
  milestone for other platforms.

## D2: Japanese input works with the standard text input

Checked on 2026-12-22 with COSMIC (cosmic-comp 1.0.0), fcitx5 and Mozc, over `zwp_text_input_v3`, in a
`gpui-component` text input:

- The preedit text is shown, underlined, in the field.
- The candidate window opens at the cursor.
- The chosen candidate is committed into the field.

To keep in mind:

- The value of the input includes the preedit text while it is being composed.
- **Not checked:** moving between clauses, other compositors and input methods, scaled outputs.
- **Not checked, and the main remaining risk:** an element of our own, such as the terminal, has to implement GPUI's input
  handler itself. This result covers the component's text input only.
