# Phone motion fixtures

Our own recordings from a Samsung SM-S948B (Android 17, STMicro LSM6DSV accelerometer and
gyroscope), streamed with the M0.6 spike app and `phone-link receive --out`. No game content.

Columns: `t_us` (microseconds from the first sample, phone sensor clock), `sensor` (`a`
accelerometer, `g` gyroscope), then `x`, `y`, `z`.

- Units: accelerometer in m/s^2 with gravity included, gyroscope in rad/s.
- Frame: the Android device frame, x toward the right edge, y toward the top edge, z out of the
  screen. The accelerometer reads +9.8 m/s^2 on the axis that points up.
- Holding: like a Wii Remote, screen up and the top edge pointing at the TV.
- Rate: both sensors at about 455 Hz (2.2 ms apart).

| File | Length | Move |
|------|--------|------|
| `poses.csv` | 6 s | held tilted, rolled left and right (not a clean axis check) |
| `wave.csv` | 4 s | arm swung side to side |
