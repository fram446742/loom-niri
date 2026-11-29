# ext-idle-notify activity check (2026-11-29, Machine A)

## Probe correction

The first probe bound the *last* `wl_seat` global, which is the agent seat; the
user's seat is the first global. `idle_notify_probe.c` now binds the first seat
only and documents why.

## Results on the live session

With a 3 s timeout:

| Input | Output |
|---|---|
| none | `IDLED +3.00` |
| `zwlr_virtual_pointer_v1` motion every 0.5 s | no IDLED |
| `zwp_virtual_keyboard_v1` F24 press/release every 0.4 s | no IDLED |
| agent-seat pointer moves | `IDLED +3.00` (agent activity does not count as user activity) |

Both synthetic main-seat pointer and keyboard events go through the same
`process_input_event` path as libinput, and both reset the idle notification.
Conclusion: Loom's ext-idle-notify reset works; the reported lock/suspend
despite activity is not explained by the compositor's idle notifier. The
remaining suspects are Noctalia's own idle policy/logind hint or activity on a
different seat. No code change made.
