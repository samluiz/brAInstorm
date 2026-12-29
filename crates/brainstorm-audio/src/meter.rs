//! Capture streams that measure the RMS of each source.
use crate::AudioEvent;
use anyhow::Context;
use brainstorm_core::Source;
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamListener, StreamRc};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

const RATE: u32 = 48_000;
/// Frames in a 10 ms block.
const BLOCK: u32 = RATE / 100;
const FLOOR: f32 = -120.0;
/// No blocks for this long means the node is stopped: it is silence.
const IDLE: Duration = Duration::from_millis(100);

struct Accumulator {
    sum: f64,
    samples: u32,
    channels: u32,
    source: Source,
    events: Sender<AudioEvent>,
    last: Rc<Cell<Instant>>,
}

impl Accumulator {
    fn add(&mut self, bytes: &[u8]) {
        for sample in bytes.chunks_exact(4) {
            let v = f64::from(f32::from_le_bytes(sample.try_into().expect("4 bytes")));
            self.sum += v * v;
            self.samples += 1;
            if self.samples >= BLOCK * self.channels {
                let dbfs = dbfs(self.sum, self.samples);
                let _ = self.events.send(AudioEvent::Level {
                    source: self.source.clone(),
                    dbfs,
                });
                self.sum = 0.0;
                self.samples = 0;
                self.last.set(Instant::now());
            }
        }
    }
}

fn dbfs(sum_of_squares: f64, samples: u32) -> f32 {
    let mean = sum_of_squares / f64::from(samples.max(1));
    ((10.0 * mean.log10()) as f32).max(FLOOR)
}

pub(crate) struct LevelMeter {
    // Order matters: the listener is dropped before the stream.
    _listener: StreamListener<Accumulator>,
    _stream: StreamRc,
    source: Source,
    last: Rc<Cell<Instant>>,
}

impl LevelMeter {
    /// Emits silence while the stream receives no data (suspended or idle node).
    pub fn fill_silence(&self, events: &Sender<AudioEvent>) {
        if self.last.get().elapsed() > IDLE {
            let _ = events.send(AudioEvent::Level {
                source: self.source.clone(),
                dbfs: FLOOR,
            });
        }
    }

    pub fn new(
        core: &pw::core::CoreRc,
        name: &str,
        target: &str,
        monitor: bool,
        source: Source,
        events: Sender<AudioEvent>,
    ) -> anyhow::Result<Self> {
        let mut props = properties! {
            "media.type" => "Audio",
            "media.category" => "Capture",
            "node.name" => name,
            "node.description" => "brAInstorm meter",
            "target.object" => target,
            // Passive: does not wake the device up just to measure.
            "node.passive" => "true",
            // Never fall back to the default device if the target goes away.
            "node.dont-reconnect" => "true",
            "node.dont-fallback" => "true",
            "node.dont-move" => "true",
            "state.restore-target" => "false",
            "state.restore-props" => "false",
        };
        if monitor {
            props.insert("stream.capture.sink", "true");
        }
        let stream = StreamRc::new(core.clone(), name, props).context("creating meter")?;
        let last = Rc::new(Cell::new(Instant::now()));
        let listener = stream
            .add_local_listener_with_user_data(Accumulator {
                sum: 0.0,
                samples: 0,
                channels: 1,
                source: source.clone(),
                events,
                last: last.clone(),
            })
            .param_changed(|_, acc, id, param| {
                let Some(param) = param else { return };
                if id != spa::param::ParamType::Format.as_raw() {
                    return;
                }
                let mut info = spa::param::audio::AudioInfoRaw::new();
                if info.parse(param).is_ok() {
                    acc.channels = info.channels().max(1);
                    acc.sum = 0.0;
                    acc.samples = 0;
                }
            })
            .process(|stream, acc| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let offset = data.chunk().offset() as usize;
                let size = data.chunk().size() as usize;
                if let Some(bytes) = data.data()
                    && let Some(valid) = bytes.get(offset..offset + size)
                {
                    acc.add(valid);
                }
            })
            .register()
            .context("registering meter")?;

        let mut info = spa::param::audio::AudioInfoRaw::new();
        info.set_format(spa::param::audio::AudioFormat::F32LE);
        info.set_rate(RATE);
        let object = spa::pod::Object {
            type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
            id: spa::param::ParamType::EnumFormat.as_raw(),
            properties: info.into(),
        };
        let bytes = spa::pod::serialize::PodSerializer::serialize(
            std::io::Cursor::new(Vec::new()),
            &spa::pod::Value::Object(object),
        )
        .context("serializing the format")?
        .0
        .into_inner();
        let mut params = [spa::pod::Pod::from_bytes(&bytes).context("invalid format")?];
        // No RT_PROCESS: the callback runs on the loop itself, where allocating is safe.
        stream
            .connect(
                spa::utils::Direction::Input,
                None,
                StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS,
                &mut params,
            )
            .context("connecting meter")?;
        Ok(Self {
            _listener: listener,
            _stream: stream,
            source,
            last,
        })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dbfs_has_a_floor() {
        assert_eq!(super::dbfs(0.0, 480), -120.0);
        assert!((super::dbfs(480.0 * 0.25, 480) + 6.02).abs() < 0.01);
    }
}
