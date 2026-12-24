//! `Workspace.batch`: several actions of a script as one undoable operation.

use doctor_toolkit::workspace::Workspace as Changes;
use doctor_toolkit::workspace::lock::WorkspaceLock;
use doctor_toolkit::{Result, identity};
use pyo3::prelude::*;

use crate::error::ResultExt;
use crate::workspace::Workspace;

/// The open batches of a workspace, the outermost first: the operations in
/// effect when each began. The lock is held until the outermost ends, and
/// until then nothing is written but the data of the changes.
pub struct Open {
    _lock: WorkspaceLock,
    since: Vec<usize>,
}

/// `with workspace.batch(label):` — what the block records becomes one
/// undoable operation `label`; an exception takes all of it back.
#[pyclass(module = "doctor_toolkit", frozen)]
pub struct Batch {
    workspace: Py<Workspace>,
    label: String,
}

/// Ends the innermost of `since`: joined under `label`, or taken back.
fn end(ws: &mut Changes, since: usize, label: Option<&str>, outermost: bool) -> Result<()> {
    let joined = match label {
        Some(label) => ws.squash(since.min(ws.head()), label).map(|_| ()),
        None => Ok(()),
    };
    let taken_back = match (label, &joined) {
        (Some(_), Ok(())) => Ok(()),
        _ => ws.rollback(since.min(ws.head())).map(|_| ()),
    };
    let written = match outermost {
        true => ws.end_batch(),
        false => Ok(()),
    };
    identity::keep(ws);
    joined.and(taken_back).and(written)
}

#[pymethods]
impl Batch {
    fn __enter__(&self, py: Python<'_>) -> PyResult<Py<Workspace>> {
        let mut workspace = self.workspace.bind(py).try_borrow_mut()?;
        let lock = workspace.lock()?;
        let (open, ws) = workspace.batch();
        if let Some(lock) = lock {
            ws.begin_batch().py()?;
            *open = Some(Open {
                _lock: lock,
                since: Vec::new(),
            });
        }
        if let Some(open) = open {
            open.since.push(ws.head());
        }
        drop(workspace);
        Ok(self.workspace.clone_ref(py))
    }

    #[pyo3(signature = (exc_type, _exc_value, _traceback))]
    fn __exit__(
        &self,
        py: Python<'_>,
        exc_type: Option<Bound<'_, PyAny>>,
        _exc_value: Option<Bound<'_, PyAny>>,
        _traceback: Option<Bound<'_, PyAny>>,
    ) -> PyResult<bool> {
        let mut workspace = self.workspace.bind(py).try_borrow_mut()?;
        let (open, ws) = workspace.batch();
        let Some((since, outermost)) = open
            .as_mut()
            .and_then(|open| Some((open.since.pop()?, open.since.is_empty())))
        else {
            return Ok(false);
        };
        let label = exc_type.is_none().then_some(self.label.as_str());
        let ended = py.detach(|| end(ws, since, label, outermost));
        if outermost {
            *open = None;
        }
        ended.py()?;
        Ok(false)
    }
}

#[pymethods]
impl Workspace {
    /// Joins several actions into one undoable operation:
    ///
    /// ```python
    /// with ws.batch("A yard behind the bank"):
    ///     ws.add_stream("gf2/doctor/yard", parent="gf2/miami")
    ///     ws.add_simgroup("gf2/doctor/yard")
    /// ```
    ///
    /// `undo` takes back the whole block. An exception in the block takes
    /// back everything it recorded and goes on. The workspace on disk is
    /// written once, at the end, and stays locked until then; a script that
    /// is killed leaves it as it was. Blocks can be nested: an inner one
    /// that fails takes back its own part only. `undo`, `redo`, `reload`,
    /// `apply` and `unapply` are refused inside.
    #[pyo3(name = "batch")]
    fn batch_py(slf: Py<Self>, label: String) -> Batch {
        Batch {
            workspace: slf,
            label,
        }
    }
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Batch>()?;
    Ok(())
}
