//! The streams around the mixers: one that listens to each voice and one that speaks into
//! each AI's microphone. They are linked by the engine, never by the session manager.
use crate::mixer::{Mixer, RATE};
use anyhow::Context;
use brainstorm_core::{AiId, Source};
use pipewire as pw;
use pw::properties::properties;
use pw::spa;
use pw::stream::{StreamFlags, StreamListener, StreamRc};
use std::cell::RefCell;
use std::rc::Rc;

/// The mixer of each AI's microphone.
pub(crate) type Mixers = Rc<RefCell<Vec<(AiId, Mixer)>>>;

pub(crate) struct Relay {
    // Order matters: the listener is dropped before the stream.
    _listener: StreamListener<()>,
    _stream: StreamRc,
}

fn stream(core: &pw::core::CoreRc, name: &str, input: bool) -> anyhow::Result<StreamRc> {
    let props = properties! {
        "media.type" => "Audio",
        "media.category" => if input { "Capture" } else { "Playback" },
        "node.name" => name,
        "node.description" => "brAInstorm relay",
        "node.autoconnect" => "false",
        "node.latency" => "480/48000",
        "state.restore-target" => "false",
        "state.restore-props" => "false",
    };
    StreamRc::new(core.clone(), name, props).context("creating relay")
}

fn connect(stream: &StreamRc, direction: spa::utils::Direction) -> anyhow::Result<()> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(RATE);
    info.set_channels(1);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    info.set_position(position);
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
    // No RT_PROCESS: the callbacks run on the loop itself, where allocating is safe and
    // the mixers need no lock.
    stream
        .connect(direction, None, StreamFlags::MAP_BUFFERS, &mut params)
        .context("connecting relay")
}

impl Relay {
    /// Hands one voice to every mixer.
    pub fn listen(
        core: &pw::core::CoreRc,
        name: &str,
        source: Source,
        mixers: Mixers,
    ) -> anyhow::Result<Self> {
        let stream = stream(core, name, true)?;
        let listener = stream
            .add_local_listener_with_user_data(())
            .process(move |stream, ()| {
                while let Some(mut buffer) = stream.dequeue_buffer() {
                    let Some(data) = buffer.datas_mut().first_mut() else {
                        return;
                    };
                    let offset = data.chunk().offset() as usize;
                    let size = data.chunk().size() as usize;
                    let Some(bytes) = data.data().and_then(|b| b.get(offset..offset + size)) else {
                        return;
                    };
                    for (_, mixer) in mixers.borrow_mut().iter_mut() {
                        let samples = bytes
                            .chunks_exact(4)
                            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                        mixer.push(&source, samples);
                    }
                }
            })
            .register()
            .context("registering relay")?;
        connect(&stream, spa::utils::Direction::Input)?;
        Ok(Self {
            _listener: listener,
            _stream: stream,
        })
    }

    /// Plays the mixer of `ai`.
    pub fn speak(
        core: &pw::core::CoreRc,
        name: &str,
        ai: AiId,
        mixers: Mixers,
    ) -> anyhow::Result<Self> {
        let stream = stream(core, name, false)?;
        let mut samples = Vec::new();
        let listener = stream
            .add_local_listener_with_user_data(())
            .process(move |stream, ()| {
                let Some(mut buffer) = stream.dequeue_buffer() else {
                    return;
                };
                let wanted = buffer.requested() as usize;
                let Some(data) = buffer.datas_mut().first_mut() else {
                    return;
                };
                let Some(bytes) = data.data() else { return };
                let mut frames = bytes.len() / 4;
                if wanted > 0 {
                    frames = frames.min(wanted);
                }
                samples.resize(frames, 0.0);
                if let Some((_, mixer)) = mixers.borrow_mut().iter_mut().find(|(a, _)| *a == ai) {
                    mixer.pull(&mut samples);
                }
                for (out, sample) in bytes.chunks_exact_mut(4).zip(&samples) {
                    out.copy_from_slice(&sample.to_le_bytes());
                }
                let chunk = data.chunk_mut();
                *chunk.offset_mut() = 0;
                *chunk.stride_mut() = 4;
                *chunk.size_mut() = (frames * 4) as u32;
            })
            .register()
            .context("registering relay")?;
        connect(&stream, spa::utils::Direction::Output)?;
        Ok(Self {
            _listener: listener,
            _stream: stream,
        })
    }
}
