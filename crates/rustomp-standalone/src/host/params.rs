// SPDX-License-Identifier: GPL-3.0-or-later

//! Type-erased parameter handling: snapshots for `state.toml`, restoring values,
//! and the `PluginState` bridge used by `GuiContext`.
//!
//! nih-plug keeps the parameter setters private because only its own wrappers
//! were expected to be hosts. rustomp-standalone uses a small additive fork that
//! makes `ParamPtr::set_normalized_value` / `update_smoother` public; see
//! `docs/adr/0002-nih-plug-param-patch.md`.

use std::collections::BTreeMap;

use nih_plug::prelude::{ParamPtr, Params};
use nih_plug::wrapper::state::{ParamValue, PluginState};

/// The four nih-plug parameter kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParamKind {
    Float,
    Int,
    Bool,
    Enum,
}

/// One parameter, captured once at startup. The `ParamPtr` is valid for as long
/// as the `Arc<dyn Params>` (and therefore the plugin) is alive.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ParamInfo {
    pub ptr: ParamPtr,
    pub kind: ParamKind,
}

/// Build the stable parameter list once. The order and IDs come from the
/// plugin's `Params` object and never change at runtime.
pub(crate) fn collect_param_infos(params: &dyn Params) -> Vec<(String, ParamInfo)> {
    params
        .param_map()
        .into_iter()
        .map(|(id, ptr, _group)| {
            let kind = match ptr {
                ParamPtr::FloatParam(_) => ParamKind::Float,
                ParamPtr::IntParam(_) => ParamKind::Int,
                ParamPtr::BoolParam(_) => ParamKind::Bool,
                ParamPtr::EnumParam(_) => ParamKind::Enum,
            };
            (id, ParamInfo { ptr, kind })
        })
        .collect()
}

/// Snapshot of every parameter as a TOML scalar: floats stay floats, ints and
/// enum variant indices stay integers, booleans stay booleans. This is exactly
/// the `[parameters]` table of `state.toml`.
pub(crate) fn snapshot_parameters(infos: &[(String, ParamInfo)]) -> BTreeMap<String, toml::Value> {
    infos
        .iter()
        .map(|(id, info)| (id.clone(), param_to_toml(info)))
        .collect()
}

fn param_to_toml(info: &ParamInfo) -> toml::Value {
    unsafe {
        match info.ptr {
            ParamPtr::FloatParam(_) => {
                toml::Value::Float(info.ptr.unmodulated_plain_value() as f64)
            }
            ParamPtr::IntParam(_) => {
                toml::Value::Integer(info.ptr.unmodulated_plain_value().round() as i64)
            }
            ParamPtr::BoolParam(_) => {
                toml::Value::Boolean(info.ptr.unmodulated_plain_value() >= 0.5)
            }
            ParamPtr::EnumParam(_) => {
                toml::Value::Integer(info.ptr.unmodulated_plain_value().round() as i64)
            }
        }
    }
}

/// Restore a parameter from a TOML scalar.
///
/// The value is clamped by nih-plug's own range/snapping code; a wrong TOML type
/// or an enum id that no longer exists is reported back and the parameter keeps
/// its default. Return values are used for the startup warning and tests.
pub(crate) fn apply_toml_value(
    info: &ParamInfo,
    value: &toml::Value,
    sample_rate: f32,
    reset_smoother: bool,
) -> Result<(), String> {
    unsafe {
        match (info.kind, value) {
            (_, toml::Value::String(id)) if info.kind == ParamKind::Enum => {
                if let ParamPtr::EnumParam(param) = info.ptr {
                    if (*param).set_from_id(id) {
                        info.ptr.update_smoother(sample_rate, reset_smoother);
                        Ok(())
                    } else {
                        Err(format!("unknown enum id {id:?}"))
                    }
                } else {
                    unreachable!("kind/ptr mismatch")
                }
            }
            (ParamKind::Float, toml::Value::Float(value)) => {
                set_plain_scalar(info, *value as f32, sample_rate, reset_smoother);
                Ok(())
            }
            (ParamKind::Float, toml::Value::Integer(value)) => {
                set_plain_scalar(info, *value as f32, sample_rate, reset_smoother);
                Ok(())
            }
            (ParamKind::Int, toml::Value::Integer(value)) => {
                set_plain_scalar(info, *value as f32, sample_rate, reset_smoother);
                Ok(())
            }
            (ParamKind::Int, toml::Value::Float(value)) => {
                set_plain_scalar(info, *value as f32, sample_rate, reset_smoother);
                Ok(())
            }
            (ParamKind::Bool, toml::Value::Boolean(value)) => {
                let normalized = if *value { 1.0 } else { 0.0 };
                info.ptr.set_normalized_value(normalized);
                info.ptr.update_smoother(sample_rate, reset_smoother);
                Ok(())
            }
            (ParamKind::Enum, toml::Value::Integer(value)) => {
                set_plain_scalar(info, *value as f32, sample_rate, reset_smoother);
                Ok(())
            }
            (kind, value) => Err(format!(
                "expected {}, found {}",
                kind_name(kind),
                value.type_str()
            )),
        }
    }
}

unsafe fn set_plain_scalar(info: &ParamInfo, plain: f32, sample_rate: f32, reset_smoother: bool) {
    unsafe {
        let normalized = info.ptr.preview_normalized(plain).clamp(0.0, 1.0);
        info.ptr.set_normalized_value(normalized);
        info.ptr.update_smoother(sample_rate, reset_smoother);
    }
}

fn kind_name(kind: ParamKind) -> &'static str {
    match kind {
        ParamKind::Float => "a floating point number",
        ParamKind::Int => "an integer",
        ParamKind::Bool => "a boolean",
        ParamKind::Enum => "an enum index or string id",
    }
}

/// Restore all parameters from a TOML map. Unknown ids and wrong types are
/// collected as warnings; valid values are applied.
pub(crate) fn apply_parameter_map(
    infos: &[(String, ParamInfo)],
    values: &BTreeMap<String, toml::Value>,
    sample_rate: f32,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for (id, info) in infos {
        let Some(value) = values.get(id) else {
            continue; // Missing parameters keep their plugin default (FR-95).
        };
        if let Err(error) = apply_toml_value(info, value, sample_rate, true) {
            warnings.push(format!(
                "state.toml: parameter {id:?} was ignored ({error})"
            ));
        }
    }
    for id in values.keys() {
        if !infos.iter().any(|(known, _)| known == id) {
            warnings.push(format!("state.toml: unknown parameter {id:?} was ignored"));
        }
    }
    warnings
}

/// Reset every parameter to its plugin default and reset the smoothers.
pub(crate) fn reset_parameters(infos: &[(String, ParamInfo)], sample_rate: f32) {
    for (_, info) in infos {
        unsafe {
            let normalized = info.ptr.default_normalized_value().clamp(0.0, 1.0);
            info.ptr.set_normalized_value(normalized);
            info.ptr.update_smoother(sample_rate, true);
        }
    }
}

/// Reset all smoothers to their current values (used after a sample rate change
/// or after restoring state before `initialize`).
pub(crate) fn reset_smoothers(infos: &[(String, ParamInfo)], sample_rate: f32) {
    for (_, info) in infos {
        unsafe {
            info.ptr.update_smoother(sample_rate, true);
        }
    }
}

/// Serialize the parameters into the object exposed to plugin GUIs through
/// [`GuiContext::get_state`](nih_plug::prelude::GuiContext::get_state).
pub(crate) fn plugin_state(
    infos: &[(String, ParamInfo)],
    params: &dyn Params,
    version: &str,
) -> PluginState {
    let mut params_map = BTreeMap::new();
    for (id, info) in infos {
        let value = unsafe {
            match info.ptr {
                ParamPtr::FloatParam(_) => ParamValue::F32(info.ptr.unmodulated_plain_value()),
                ParamPtr::IntParam(_) => {
                    ParamValue::I32(info.ptr.unmodulated_plain_value().round() as i32)
                }
                ParamPtr::BoolParam(_) => {
                    ParamValue::Bool(info.ptr.unmodulated_plain_value() >= 0.5)
                }
                ParamPtr::EnumParam(param) => match (*param).unmodulated_plain_id() {
                    Some(value_id) => ParamValue::String(value_id.to_owned()),
                    None => ParamValue::I32(info.ptr.unmodulated_plain_value().round() as i32),
                },
            }
        };
        params_map.insert(id.clone(), value);
    }
    PluginState {
        version: version.to_owned(),
        params: params_map,
        fields: params.serialize_fields(),
    }
}

/// Apply a `PluginState` coming from the plugin's own GUI (preset management).
/// Returns warnings for values that do not match the current parameter type.
pub(crate) fn apply_plugin_state(
    infos: &[(String, ParamInfo)],
    params: &dyn Params,
    state: &PluginState,
    sample_rate: f32,
) -> Vec<String> {
    let mut warnings = Vec::new();
    for (id, value) in &state.params {
        let info = infos
            .iter()
            .find(|(known, _)| known == id)
            .map(|(_, info)| *info);
        let Some(info) = info else {
            warnings.push(format!("set_state: unknown parameter {id:?}"));
            continue;
        };
        let result = unsafe {
            match (info.kind, value) {
                (ParamKind::Float, ParamValue::F32(value)) => {
                    set_plain_scalar(&info, *value, sample_rate, true);
                    Ok(())
                }
                (ParamKind::Int, ParamValue::I32(value)) => {
                    set_plain_scalar(&info, *value as f32, sample_rate, true);
                    Ok(())
                }
                (ParamKind::Bool, ParamValue::Bool(value)) => {
                    info.ptr
                        .set_normalized_value(if *value { 1.0 } else { 0.0 });
                    info.ptr.update_smoother(sample_rate, true);
                    Ok(())
                }
                (ParamKind::Enum, ParamValue::I32(value)) => {
                    set_plain_scalar(&info, *value as f32, sample_rate, true);
                    Ok(())
                }
                (ParamKind::Enum, ParamValue::String(id)) => {
                    if let ParamPtr::EnumParam(param) = info.ptr {
                        if (*param).set_from_id(id) {
                            info.ptr.update_smoother(sample_rate, true);
                        } else {
                            warnings.push(format!("set_state: unknown enum id {id:?}"));
                        }
                        Ok(())
                    } else {
                        unreachable!()
                    }
                }
                (kind, value) => Err(format!(
                    "set_state: parameter {id:?} expected {}, got {value:?}",
                    kind_name(kind)
                )),
            }
        };
        if let Err(error) = result {
            warnings.push(error);
        }
    }
    params.deserialize_fields(&state.fields);
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;
    use nih_plug::prelude::{BoolParam, FloatParam, IntParam, Params};
    use std::sync::Arc;

    #[derive(Params)]
    struct TestParams {
        #[id = "gain"]
        gain: FloatParam,
        #[id = "level"]
        level: IntParam,
        #[id = "bypass"]
        bypass: BoolParam,
    }

    fn params() -> Arc<TestParams> {
        Arc::new(TestParams {
            gain: FloatParam::new(
                "Gain",
                0.5,
                nih_plug::prelude::FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            level: IntParam::new(
                "Level",
                3,
                nih_plug::prelude::IntRange::Linear { min: 0, max: 10 },
            ),
            bypass: BoolParam::new("Bypass", false),
        })
    }

    #[test]
    fn snapshot_uses_plain_values_and_types() {
        let params = params();
        let infos = collect_param_infos(&params);
        let snapshot = snapshot_parameters(&infos);
        assert_eq!(snapshot.get("gain"), Some(&toml::Value::Float(0.5)));
        assert_eq!(snapshot.get("level"), Some(&toml::Value::Integer(3)));
        assert_eq!(snapshot.get("bypass"), Some(&toml::Value::Boolean(false)));
    }

    #[test]
    fn apply_clamps_and_type_checks() {
        let params = params();
        let infos = collect_param_infos(&params);
        let mut values = BTreeMap::new();
        values.insert("gain".to_owned(), toml::Value::Float(9.0));
        values.insert("level".to_owned(), toml::Value::Boolean(true));
        values.insert("unknown".to_owned(), toml::Value::Float(1.0));
        let warnings = apply_parameter_map(&infos, &values, 48_000.0);
        assert!(warnings.iter().any(|w| w.contains("level")));
        assert!(warnings.iter().any(|w| w.contains("unknown")));
        assert_eq!(params.gain.value(), 1.0);
        assert_eq!(params.level.value(), 3);
    }

    #[test]
    fn plugin_state_roundtrip() {
        let params = params();
        let infos = collect_param_infos(&params);
        let mut state = plugin_state(&infos, &params, "0.1.0");
        state
            .params
            .insert("gain".to_owned(), ParamValue::F32(0.25));
        state
            .params
            .insert("bypass".to_owned(), ParamValue::Bool(true));
        let warnings = apply_plugin_state(&infos, &params, &state, 48_000.0);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(params.gain.value(), 0.25);
        assert!(params.bypass.value());
    }
}
