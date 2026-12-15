//! Output devices (spec 9): the list Settings, Playback shows, and the device
//! the player opens: the one chosen there, or the system default when none
//! is chosen or the chosen one is gone.

use cpal::traits::{DeviceTrait, HostTrait};
use std::str::FromStr;

/// An output device as Settings lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDevice {
    /// cpal's id, kept in the settings.
    pub id: String,
    /// The name the system gives it ("Speakers (Realtek(R) Audio)").
    pub name: String,
}

/// The system's output devices, in its order.
pub fn list() -> Vec<OutputDevice> {
    let devices = match cpal::default_host().output_devices() {
        Ok(devices) => devices,
        Err(e) => {
            log::warn!("cannot list the output devices: {e}");
            return Vec::new();
        }
    };
    devices
        .filter_map(|device| {
            let id = device.id().ok()?.to_string();
            let name = device
                .description()
                .map(|d| d.name().to_string())
                .unwrap_or_else(|_| id.clone());
            Some(OutputDevice { id, name })
        })
        .collect()
}

/// The device to open for the setting `preference` among the ids the system
/// has: the chosen one while it is there; none (the system default) when
/// nothing is chosen or it is gone.
pub fn chosen<'a>(preference: Option<&'a str>, available: &[String]) -> Option<&'a str> {
    preference.filter(|id| available.iter().any(|available| available == id))
}

/// The device to play on, and whether it follows the system default.
pub(super) fn open(preference: Option<&str>) -> Option<(cpal::Device, bool)> {
    let host = cpal::default_host();
    if let Some(id) = preference {
        match cpal::DeviceId::from_str(id)
            .ok()
            .and_then(|id| host.device_by_id(&id))
        {
            Some(device) => return Some((device, false)),
            None => log::info!("the chosen output device is not there; playing on the default"),
        }
    }
    host.default_output_device().map(|device| (device, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_device_is_used_while_it_is_there() {
        let available = vec!["wasapi:speakers".to_string(), "wasapi:usb-dac".to_string()];
        assert_eq!(
            chosen(Some("wasapi:usb-dac"), &available),
            Some("wasapi:usb-dac")
        );
        assert_eq!(
            chosen(Some("wasapi:headset"), &available),
            None,
            "unplugged"
        );
        assert_eq!(chosen(None, &available), None, "the system default");
    }

    #[test]
    fn every_listed_device_has_an_id_and_a_name() {
        for device in list() {
            assert!(!device.id.is_empty());
            assert!(!device.name.is_empty());
            assert!(
                cpal::DeviceId::from_str(&device.id).is_ok(),
                "the id reads back: {}",
                device.id
            );
        }
    }
}
