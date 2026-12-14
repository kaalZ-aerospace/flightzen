//! Native module for the `flightzen` Python package.
//!
//! Thin pyo3 bindings over `flightzen-core`. Every function returns the same
//! JSON the CLI prints (`--format json` / `jsonl` / `csv`), rendered by
//! `flightzen_core::report`; the Python package turns it into dicts.

use flightzen_core::decode::Decoder;
use flightzen_core::{dict, diff, explain as fz_explain, hex, lint, report, Dictionary};
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::{PyByteArray, PyBytes, PyString};

/// A parsed `.flightzen` dictionary. Reuse it across `lint`/`decode` calls to
/// parse once.
#[pyclass(name = "Dictionary", frozen)]
struct PyDictionary {
    text: String,
    inner: Dictionary,
}

fn py_err(e: impl std::fmt::Display) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// `(label, parsed dictionary)` from `str` (dictionary text) or a `Dictionary`.
fn as_dict(a: &Bound<'_, PyAny>) -> PyResult<(String, Dictionary)> {
    if let Ok(d) = a.cast::<PyDictionary>() {
        let d = d.borrow();
        return Ok((d.text.clone(), d.inner.clone()));
    }
    let text = a.extract::<String>().map_err(|_| {
        PyValueError::new_err("expected dictionary text, a path or a flightzen.Dictionary")
    })?;
    let d = dict::from_str(&text).map_err(py_err)?;
    Ok((text, d))
}

/// Bytes from `str` (hex text, whitespace and `#` comments ignored, same as
/// the CLI) or any buffer of `bytes`/`bytearray`/`memoryview`.
fn as_bytes(a: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(b) = a.cast::<PyBytes>() {
        return Ok(b.as_bytes().to_vec());
    }
    if let Ok(b) = a.cast::<PyByteArray>() {
        return Ok(unsafe { b.as_bytes() }.to_vec());
    }
    if let Ok(s) = a.cast::<PyString>() {
        let s = s.extract::<String>()?;
        return hex::decode(&s).map_err(py_err);
    }
    a.extract::<Vec<u8>>()
        .map_err(|_| PyValueError::new_err("expected hex text or bytes"))
}

/// `lint --format jsonl`: one JSON object per diagnostic line.
#[pyfunction]
#[pyo3(signature = (dict_src, file = None))]
fn lint_jsonl(dict_src: &Bound<'_, PyAny>, file: Option<&str>) -> PyResult<String> {
    let (text, d) = as_dict(dict_src)?;
    let diags = lint::lint(&d);
    Ok(report::lint_jsonl(&diags, file, Some(&text)))
}

/// True when the CLI would exit non-zero for this dictionary
/// (`errors > 0`, or warnings with `--deny-warnings`).
#[pyfunction]
#[pyo3(signature = (dict_src, deny_warnings = false))]
fn lint_fails(dict_src: &Bound<'_, PyAny>, deny_warnings: bool) -> PyResult<bool> {
    let (_, d) = as_dict(dict_src)?;
    let diags = lint::lint(&d);
    let errors = lint::error_count(&diags);
    Ok(errors > 0 || (deny_warnings && diags.len() > errors))
}

/// `decode` output: `format` is "jsonl" or "csv" (same bytes as the CLI).
#[pyfunction]
#[pyo3(signature = (dict_src, data, format = "jsonl", frames = false, keep_idle = false))]
fn decode(
    dict_src: &Bound<'_, PyAny>,
    data: &Bound<'_, PyAny>,
    format: &str,
    frames: bool,
    keep_idle: bool,
) -> PyResult<String> {
    let (_, d) = as_dict(dict_src)?;
    let bytes = as_bytes(data)?;
    let mut dec = Decoder::new(&d);
    dec.keep_idle = keep_idle;
    let events = if frames {
        let cfg = d.mission.tm_frame.ok_or_else(|| {
            PyValueError::new_err("frames=True needs [mission].tm_frame in the dictionary")
        })?;
        dec.decode_frames(&bytes, &cfg)
    } else {
        dec.decode_packets(&bytes)
    };
    match format {
        "jsonl" => Ok(report::events_jsonl(&events, &d, frames)),
        "csv" => Ok(report::events_csv(&events)),
        other => Err(PyValueError::new_err(format!(
            "unknown decode format `{other}`"
        ))),
    }
}

/// True when `--fail-on-anomaly` would make the CLI exit non-zero.
#[pyfunction]
#[pyo3(signature = (dict_src, data, frames = false, keep_idle = false))]
fn decode_has_anomalies(
    dict_src: &Bound<'_, PyAny>,
    data: &Bound<'_, PyAny>,
    frames: bool,
    keep_idle: bool,
) -> PyResult<bool> {
    let (_, d) = as_dict(dict_src)?;
    let bytes = as_bytes(data)?;
    let mut dec = Decoder::new(&d);
    dec.keep_idle = keep_idle;
    let events = if frames {
        let cfg = d.mission.tm_frame.ok_or_else(|| {
            PyValueError::new_err("frames=True needs [mission].tm_frame in the dictionary")
        })?;
        dec.decode_frames(&bytes, &cfg)
    } else {
        dec.decode_packets(&bytes)
    };
    Ok(report::anomaly_count(&events) > 0)
}

/// `diff --format json`: the report object (`pass` reflects the flags).
#[pyfunction]
#[pyo3(signature = (old, new, allow_breaking = false, no_version_check = false))]
fn diff_json(
    old: &Bound<'_, PyAny>,
    new: &Bound<'_, PyAny>,
    allow_breaking: bool,
    no_version_check: bool,
) -> PyResult<String> {
    let (_, old_d) = as_dict(old)?;
    let (_, new_d) = as_dict(new)?;
    let r = diff::diff(&old_d, &new_d);
    let fail = report::diff_fails(&r, allow_breaking, no_version_check);
    Ok(report::diff_json(&r, fail))
}

/// `explain` output: `format` is "json" (parsed report) or "text"
/// (the CLI's bit-by-bit rendering). `mode` is "auto", "packets" or "frames".
#[pyfunction]
#[pyo3(signature = (data, dict_src = None, format = "json", mode = "auto"))]
fn explain(
    data: &Bound<'_, PyAny>,
    dict_src: Option<&Bound<'_, PyAny>>,
    format: &str,
    mode: &str,
) -> PyResult<String> {
    let bytes = as_bytes(data)?;
    let d = match dict_src {
        Some(a) if !a.is_none() => Some(as_dict(a)?.1),
        _ => None,
    };
    let mode = match mode {
        "auto" => fz_explain::Mode::Auto,
        "packets" => fz_explain::Mode::Packets,
        "frames" => fz_explain::Mode::Frames,
        other => return Err(PyValueError::new_err(format!("unknown mode `{other}`"))),
    };
    let e = fz_explain::explain(&bytes, d.as_ref(), mode);
    match format {
        "json" => Ok(e.to_json()),
        "text" => Ok(e.to_text() + "\n"),
        other => Err(PyValueError::new_err(format!(
            "unknown explain format `{other}`"
        ))),
    }
}

/// Canonical form of dictionary text (`flightzen fmt`).
#[pyfunction]
fn fmt(text: &str) -> PyResult<String> {
    dict::reformat(text).map_err(py_err)
}

/// `flightzen gen` output for `target` "c", "python" or "xtce".
#[pyfunction]
#[pyo3(signature = (dict_src, target))]
fn gen(dict_src: &Bound<'_, PyAny>, target: &str) -> PyResult<String> {
    let (_, d) = as_dict(dict_src)?;
    let errors = lint::error_count(&lint::lint(&d));
    if errors > 0 {
        return Err(PyValueError::new_err(format!(
            "{errors} lint error(s); fix them before generating code"
        )));
    }
    match target {
        "c" => Ok(flightzen_core::codegen::c::generate(&d)),
        "python" | "py" => Ok(flightzen_core::codegen::python::generate(&d)),
        "xtce" => Ok(flightzen_core::codegen::xtce::generate(&d)),
        other => Err(PyValueError::new_err(format!("unknown target `{other}`"))),
    }
}

/// The `flightzen rules` list as a JSON object `{code: text}`.
#[pyfunction]
fn rules() -> String {
    let mut o = flightzen_core::json::Obj::new();
    for (code, what) in lint::RULES {
        o.str(code, what);
    }
    o.finish()
}

/// `flightzen --version` text.
#[pyfunction]
fn version() -> String {
    format!(
        "flightzen {} (dictionary model v{})",
        env!("CARGO_PKG_VERSION"),
        flightzen_core::MODEL_VERSION
    )
}

#[pymethods]
impl PyDictionary {
    #[new]
    fn new(text: &str) -> PyResult<Self> {
        let inner = dict::from_str(text).map_err(py_err)?;
        Ok(Self {
            text: text.to_string(),
            inner,
        })
    }

    /// The dictionary in canonical form (`dict::to_string`, comment-free).
    fn canonical(&self) -> String {
        dict::to_string(&self.inner)
    }

    /// `{name, version, packets, parameters, commands}` as JSON.
    fn summary(&self) -> String {
        let mut o = flightzen_core::json::Obj::new();
        o.str("name", &self.inner.mission.name);
        o.str("version", &self.inner.mission.version.to_string());
        o.num("packets", self.inner.packets.len());
        o.num("parameters", self.inner.parameter_count());
        o.num("commands", self.inner.commands.len());
        o.finish()
    }

    fn __repr__(&self) -> String {
        let s = self.summary();
        format!("flightzen.Dictionary({s})")
    }
}

#[pymodule]
fn flightzen_native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<PyDictionary>()?;
    m.add_function(wrap_pyfunction!(lint_jsonl, m)?)?;
    m.add_function(wrap_pyfunction!(lint_fails, m)?)?;
    m.add_function(wrap_pyfunction!(decode, m)?)?;
    m.add_function(wrap_pyfunction!(decode_has_anomalies, m)?)?;
    m.add_function(wrap_pyfunction!(diff_json, m)?)?;
    m.add_function(wrap_pyfunction!(explain, m)?)?;
    m.add_function(wrap_pyfunction!(fmt, m)?)?;
    m.add_function(wrap_pyfunction!(gen, m)?)?;
    m.add_function(wrap_pyfunction!(rules, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    Ok(())
}
