// SPDX-License-Identifier: GPL-3.0-or-later

//! Device enumeration. Device probing happens on the control thread and never
//! blocks the audio callback.

use std::collections::BTreeSet;

use cpal::traits::{DeviceTrait, HostTrait};
use cpal::{SupportedBufferSize, SupportedStreamConfigRange};

use crate::error::AudioError;
use crate::settings::{BackendKind, DeviceId, COMMON_SAMPLE_RATES};
use crate::status::{DeviceCatalog, DeviceInfo};

/// Enumerate the devices for `backend`.
///
/// `Auto`/`Cpal` use CPAL's default platform host, `Asio` uses CPAL's ASIO host
/// (Windows + `asio` feature only), and JACK/dummy have no CPAL devices.
pub(crate) fn enumerate(backend: BackendKind) -> DeviceCatalog {
    match backend {
        BackendKind::Auto | BackendKind::Cpal => enumerate_cpal(None, backend),
        BackendKind::Asio => {
            #[cfg(all(target_os = "windows", feature = "asio"))]
            {
                enumerate_cpal(Some(cpal::HostId::Asio), backend)
            }
            #[cfg(not(all(target_os = "windows", feature = "asio")))]
            {
                DeviceCatalog {
                    backend,
                    backend_label: "ASIO (unavailable in this build)".to_owned(),
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    error: Some(
                        AudioError::NoBackend.user_message().with_hint(
                            "ASIO is only compiled in with `--features asio` on Windows.",
                        ),
                    ),
                }
            }
        }
        BackendKind::Jack => jack_catalog(),
        BackendKind::Dummy => DeviceCatalog {
            backend,
            backend_label: "Dummy (no audio)".to_owned(),
            ..Default::default()
        },
    }
}

fn enumerate_cpal(host_id: Option<cpal::HostId>, requested: BackendKind) -> DeviceCatalog {
    let host = match host_id {
        Some(id) => match cpal::host_from_id(id) {
            Ok(host) => host,
            Err(error) => {
                return DeviceCatalog {
                    backend: requested,
                    backend_label: requested.label().to_owned(),
                    inputs: Vec::new(),
                    outputs: Vec::new(),
                    error: Some(
                        AudioError::NoBackend
                            .user_message()
                            .with_hint(format!("The requested host API is unavailable: {error}")),
                    ),
                }
            }
        },
        None => cpal::default_host(),
    };

    let host_name = format!("{:?}", host.id());
    let default_input = host.default_input_device().and_then(|d| d.name().ok());
    let default_output = host.default_output_device().and_then(|d| d.name().ok());

    let mut catalog = DeviceCatalog {
        backend: requested,
        backend_label: host_name.clone(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        error: None,
    };

    match host.input_devices() {
        Ok(devices) => {
            for device in devices {
                let Ok(name) = device.name() else { continue };
                let configs: Vec<SupportedStreamConfigRange> =
                    match device.supported_input_configs() {
                        Ok(configs) => configs.collect(),
                        Err(error) => {
                            log::debug!("input device {name:?}: {error}");
                            Vec::new()
                        }
                    };
                let info = device_info(
                    &name,
                    &host_name,
                    default_input.as_deref() == Some(name.as_str()),
                    &configs,
                );
                catalog.inputs.push(info);
            }
        }
        Err(error) => {
            catalog.error = Some(AudioError::Enumerate(error).user_message());
        }
    }

    match host.output_devices() {
        Ok(devices) => {
            for device in devices {
                let Ok(name) = device.name() else { continue };
                let configs: Vec<SupportedStreamConfigRange> =
                    match device.supported_output_configs() {
                        Ok(configs) => configs.collect(),
                        Err(error) => {
                            log::debug!("output device {name:?}: {error}");
                            Vec::new()
                        }
                    };
                let info = device_info(
                    &name,
                    &host_name,
                    default_output.as_deref() == Some(name.as_str()),
                    &configs,
                );
                catalog.outputs.push(info);
            }
        }
        Err(error) => {
            catalog.error = Some(AudioError::Enumerate(error).user_message());
        }
    }

    deduplicate_instances(&mut catalog.inputs);
    deduplicate_instances(&mut catalog.outputs);
    catalog
}

fn jack_catalog() -> DeviceCatalog {
    DeviceCatalog {
        backend: BackendKind::Jack,
        backend_label: "JACK".to_owned(),
        inputs: Vec::new(),
        outputs: Vec::new(),
        error: None,
    }
}

fn device_info(
    name: &str,
    host: &str,
    is_default: bool,
    configs: &[SupportedStreamConfigRange],
) -> DeviceInfo {
    let mut channels = 0u32;
    let mut rates: BTreeSet<u32> = BTreeSet::new();
    let mut buffer_min: Option<u32> = None;
    let mut buffer_max: Option<u32> = None;

    for config in configs {
        channels = channels.max(config.channels() as u32);
        let min = config.min_sample_rate().0;
        let max = config.max_sample_rate().0;
        for rate in COMMON_SAMPLE_RATES {
            if (*rate >= min && *rate <= max) || (min..=max).contains(rate) {
                rates.insert(*rate);
            }
            // `min..=max` covers common rates; also accept the exact bounds when
            // a device only reports a narrow non-standard range.
            if *rate >= min && *rate <= max {
                rates.insert(*rate);
            }
        }
        if rates.is_empty() {
            rates.insert(min);
        }
        if let SupportedBufferSize::Range { min, max } = config.buffer_size() {
            buffer_min = Some(buffer_min.map_or(*min, |current| current.min(*min)));
            buffer_max = Some(buffer_max.map_or(*max, |current| current.max(*max)));
        }
    }

    DeviceInfo {
        id: DeviceId::new(name, host),
        is_default,
        channels,
        sample_rates: rates.into_iter().collect(),
        buffer_range: buffer_min.zip(buffer_max),
    }
}

/// Give duplicate names within one host API a stable-within-enumeration index so
/// the UI and `audio.toml` can distinguish them.
fn deduplicate_instances(devices: &mut [DeviceInfo]) {
    let mut seen: Vec<(String, u32)> = Vec::new();
    for device in devices {
        let key = device.id.name.clone();
        let instance = match seen.iter_mut().find(|(name, _)| *name == key) {
            Some((_, next)) => {
                let instance = *next;
                *next += 1;
                instance
            }
            None => {
                seen.push((key, 1));
                0
            }
        };
        device.id.instance = instance;
    }
}

/// Choose the sample rates that the UI should offer, restricted to the selected
/// devices and (if possible) to the common list.
pub(crate) fn offered_sample_rates(
    catalog: &DeviceCatalog,
    input: Option<&DeviceId>,
    output: Option<&DeviceId>,
) -> Vec<u32> {
    let supported = catalog.common_sample_rates(input, output);
    if supported.is_empty() {
        return COMMON_SAMPLE_RATES.to_vec();
    }
    let common: Vec<u32> = COMMON_SAMPLE_RATES
        .iter()
        .copied()
        .filter(|rate| supported.contains(rate))
        .collect();
    if common.is_empty() {
        supported
    } else {
        common
    }
}

/// Choose the buffer sizes the UI should offer.
pub(crate) fn offered_buffer_sizes(
    catalog: &DeviceCatalog,
    input: Option<&DeviceId>,
    output: Option<&DeviceId>,
) -> Vec<u32> {
    let range = catalog.buffer_range(input, output);
    crate::settings::COMMON_BUFFER_SIZES
        .iter()
        .copied()
        .filter(|size| match range {
            Some((min, max)) => (*size >= min && *size <= max) || *size == 256,
            None => true,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::DeviceCatalog;

    #[test]
    fn duplicate_names_get_instances() {
        let mut devices = vec![
            DeviceInfo {
                id: DeviceId::new("Mic", "ALSA"),
                is_default: false,
                channels: 1,
                sample_rates: vec![48_000],
                buffer_range: None,
            },
            DeviceInfo {
                id: DeviceId::new("Mic", "ALSA"),
                is_default: false,
                channels: 1,
                sample_rates: vec![48_000],
                buffer_range: None,
            },
        ];
        deduplicate_instances(&mut devices);
        assert_eq!(devices[0].id.instance, 0);
        assert_eq!(devices[1].id.instance, 1);
        assert_ne!(devices[0].id.label(), devices[1].id.label());
    }

    #[test]
    fn empty_catalog_offers_common_rates() {
        let catalog = DeviceCatalog::default();
        assert_eq!(
            offered_sample_rates(&catalog, None, None),
            COMMON_SAMPLE_RATES.to_vec()
        );
    }
}
