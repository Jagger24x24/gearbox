//! The way from the mixer to the speakers of this computer.

use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::mixer::Mixer;

/// Dropping them ends the sound.
pub type Speakers = cpal::Stream;

pub fn open(mixer: Arc<Mutex<Mixer>>) -> Result<Speakers> {
    use cpal::SampleFormat;
    let device = cpal::default_host().default_output_device().context("no speakers")?;
    let config = device.default_output_config()?;
    let format = config.sample_format();
    let stream = match format {
        SampleFormat::F32 => stream::<f32>(&device, config.into(), mixer),
        SampleFormat::I16 => stream::<i16>(&device, config.into(), mixer),
        SampleFormat::I32 => stream::<i32>(&device, config.into(), mixer),
        SampleFormat::U16 => stream::<u16>(&device, config.into(), mixer),
        SampleFormat::U8 => stream::<u8>(&device, config.into(), mixer),
        _ => anyhow::bail!("the speakers want {format} samples"),
    }?;
    stream.play()?;
    Ok(stream)
}

fn stream<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    mixer: Arc<Mutex<Mixer>>,
) -> Result<Speakers> {
    let (channels, rate) = (usize::from(config.channels), config.sample_rate);
    let mut mixed = Vec::new();
    let fill = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        mixed.resize(out.len(), 0.0);
        mixer.lock().unwrap_or_else(PoisonError::into_inner).fill(&mut mixed, channels, rate);
        for (out, &sample) in out.iter_mut().zip(&mixed) {
            *out = T::from_sample_(sample);
        }
    };
    Ok(device.build_output_stream(config, fill, |error| gearbox_platform::log!("sound: {error}"), None)?)
}
