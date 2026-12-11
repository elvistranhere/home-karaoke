//! Finding audio devices by name.

use anyhow::{Context, Result, anyhow};
use cpal::Device;
use cpal::traits::{DeviceTrait, HostTrait};

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub channels: u16,
    pub sample_rate: u32,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default)]
pub struct DeviceList {
    pub inputs: Vec<DeviceInfo>,
    pub outputs: Vec<DeviceInfo>,
}

pub fn list() -> Result<DeviceList> {
    let host = cpal::default_host();
    let default_in = host.default_input_device().map(|d| d.to_string());
    let default_out = host.default_output_device().map(|d| d.to_string());

    let mut list = DeviceList::default();
    for dev in host.input_devices().context("listing input devices")? {
        if let Ok(cfg) = dev.default_input_config() {
            let name = dev.to_string();
            list.inputs.push(DeviceInfo {
                is_default: Some(&name) == default_in.as_ref(),
                name,
                channels: cfg.channels(),
                sample_rate: cfg.sample_rate(),
            });
        }
    }
    for dev in host.output_devices().context("listing output devices")? {
        if let Ok(cfg) = dev.default_output_config() {
            let name = dev.to_string();
            list.outputs.push(DeviceInfo {
                is_default: Some(&name) == default_out.as_ref(),
                name,
                channels: cfg.channels(),
                sample_rate: cfg.sample_rate(),
            });
        }
    }
    Ok(list)
}

pub fn find_input(name: Option<&str>) -> Result<Device> {
    let host = cpal::default_host();
    match name {
        None => host
            .default_input_device()
            .context("no default input device"),
        Some(name) => host
            .input_devices()?
            .find(|d| d.to_string() == name)
            .ok_or_else(|| anyhow!("input device not found: {name}")),
    }
}

pub fn find_output(name: Option<&str>) -> Result<Device> {
    let host = cpal::default_host();
    match name {
        None => host
            .default_output_device()
            .context("no default output device"),
        Some(name) => host
            .output_devices()?
            .find(|d| d.to_string() == name)
            .ok_or_else(|| anyhow!("output device not found: {name}")),
    }
}

/// Prints the device list for `--list-devices`.
pub fn print_list() -> Result<()> {
    let list = list()?;
    println!("Inputs:");
    for d in &list.inputs {
        println!(
            "  {}{}  ({} ch, {} Hz)",
            if d.is_default { "* " } else { "  " },
            d.name,
            d.channels,
            d.sample_rate
        );
    }
    println!("Outputs:");
    for d in &list.outputs {
        println!(
            "  {}{}  ({} ch, {} Hz)",
            if d.is_default { "* " } else { "  " },
            d.name,
            d.channels,
            d.sample_rate
        );
    }
    Ok(())
}
