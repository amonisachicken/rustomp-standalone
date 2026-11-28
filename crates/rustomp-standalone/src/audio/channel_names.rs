// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional platform channel names for the routing dropdowns.
//!
//! CPAL only exposes channel counts, not names. macOS provides
//! `kAudioDevicePropertyChannelNameCFString`; other platforms currently use the
//! `Input N` / `Output N` fallback in the UI.

/// Names for channels `1..=channels` for a device. Missing names are empty
/// strings so indices stay aligned with the hardware channels.
pub(crate) fn for_device(name: &str, is_input: bool, channels: u32) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        return mac::for_device(name, is_input, channels);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (name, is_input, channels);
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use core_foundation_sys::base::{CFRelease, CFTypeRef};
    use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringGetCString, CFStringRef};
    use coreaudio_sys::*;
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null;

    fn address(selector: u32, scope: u32, element: u32) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: scope,
            mElement: element,
        }
    }

    unsafe fn cf_string(value: CFStringRef) -> Option<String> {
        if value.is_null() {
            return None;
        }
        let mut buffer = [0i8; 512];
        let ok = unsafe {
            CFStringGetCString(
                value,
                buffer.as_mut_ptr(),
                buffer.len() as isize,
                kCFStringEncodingUTF8,
            )
        };
        unsafe { CFRelease(value as CFTypeRef) };
        if ok == 0 {
            return None;
        }
        let bytes: Vec<u8> = buffer
            .iter()
            .take_while(|c| **c != 0)
            .map(|c| *c as u8)
            .collect();
        String::from_utf8(bytes).ok()
    }

    unsafe fn device_name(device: AudioDeviceID) -> Option<String> {
        let mut addr = address(
            kAudioDevicePropertyDeviceNameCFString,
            kAudioObjectPropertyScopeGlobal,
            kAudioObjectPropertyElementMain,
        );
        let mut name: CFStringRef = null();
        let mut size = size_of::<CFStringRef>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                device,
                &mut addr,
                0,
                null(),
                &mut size,
                &mut name as *mut CFStringRef as *mut c_void,
            )
        };
        if status != 0 {
            return None;
        }
        unsafe { cf_string(name) }
    }

    unsafe fn channel_name(device: AudioDeviceID, is_input: bool, channel: u32) -> Option<String> {
        let scope = if is_input {
            kAudioObjectPropertyScopeInput
        } else {
            kAudioObjectPropertyScopeOutput
        };
        let mut addr = address(kAudioDevicePropertyChannelNameCFString, scope, channel);
        let mut name: CFStringRef = null();
        let mut size = size_of::<CFStringRef>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                device,
                &mut addr,
                0,
                null(),
                &mut size,
                &mut name as *mut CFStringRef as *mut c_void,
            )
        };
        if status != 0 {
            return None;
        }
        unsafe { cf_string(name) }
    }

    pub(super) fn for_device(name: &str, is_input: bool, channels: u32) -> Vec<String> {
        unsafe {
            let mut addr = address(
                kAudioHardwarePropertyDevices,
                kAudioObjectPropertyScopeGlobal,
                kAudioObjectPropertyElementMain,
            );
            let mut size = 0u32;
            if AudioObjectGetPropertyDataSize(
                kAudioObjectSystemObject,
                &mut addr,
                0,
                null(),
                &mut size,
            ) != 0
            {
                return Vec::new();
            }
            let count = size as usize / size_of::<AudioDeviceID>();
            let mut ids = vec![0 as AudioDeviceID; count];
            if AudioObjectGetPropertyData(
                kAudioObjectSystemObject,
                &mut addr,
                0,
                null(),
                &mut size,
                ids.as_mut_ptr() as *mut c_void,
            ) != 0
            {
                return Vec::new();
            }
            let Some(device) = ids
                .into_iter()
                .find(|device| device_name(*device).as_deref() == Some(name))
            else {
                return Vec::new();
            };
            (1..=channels)
                .map(|channel| channel_name(device, is_input, channel).unwrap_or_default())
                .collect()
        }
    }
}
