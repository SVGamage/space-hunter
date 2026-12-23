//! A tiny WMI client for `ROOT\CIMV2` on this machine (R24).
//!
//! Each call runs on a thread of its own: COM's mode is per thread, and the
//! app's threads may use another one. `CoInitializeSecurity` is never called,
//! as it is process-wide and belongs to the app; the security of each proxy
//! is set instead.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VT_BSTR, VT_I4, VT_UI1};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemContext, IWbemLocator, IWbemServices,
    WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_FLAG_RETURN_WBEM_COMPLETE, WBEM_GENERIC_FLAG_TYPE, WBEM_S_TIMEDOUT, WbemLocator,
};
use windows::core::{BSTR, HSTRING, IUnknown, Param};

/// How long one read may take before WMI counts as broken.
pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Changes get longer: one that is given up on may still happen.
pub(crate) const WRITE_TIMEOUT: Duration = Duration::from_secs(300);

const RPC_C_AUTHN_WINNT: u32 = 10;
const RPC_C_AUTHZ_NONE: u32 = 0;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum WmiValue {
    Null,
    Bool(bool),
    /// 64-bit integers arrive as text; see [`Row::number`].
    Number(u64),
    Text(String),
}

/// The properties asked for, by name.
#[derive(Clone, Debug, Default)]
pub(crate) struct Row(HashMap<String, WmiValue>);

impl Row {
    pub(crate) fn text(&self, name: &str) -> Option<&str> {
        match self.0.get(name)? {
            WmiValue::Text(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn number(&self, name: &str) -> Option<u64> {
        match self.0.get(name)? {
            WmiValue::Number(n) => Some(*n),
            WmiValue::Text(s) => s.parse().ok(),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn flag(&self, name: &str) -> Option<bool> {
        match self.0.get(name)? {
            WmiValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// Runs `f` with a connection, on a new thread. An error after `timeout`
/// means the thread was left behind.
pub(crate) fn with_wmi<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce(&Session) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("wmi".into())
        .spawn(move || {
            let _ = tx.send(on_com_thread(f));
        })?;
    rx.recv_timeout(timeout).unwrap_or_else(|e| {
        Err(match e {
            mpsc::RecvTimeoutError::Timeout => {
                io::Error::new(io::ErrorKind::TimedOut, "WMI did not answer")
            }
            mpsc::RecvTimeoutError::Disconnected => io::Error::other("the WMI call panicked"),
        })
    })
}

fn on_com_thread<T>(f: impl FnOnce(&Session) -> io::Result<T>) -> io::Result<T> {
    // SAFETY: a new thread, so COM is not set up yet; balanced below.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
        .ok()
        .map_err(error)?;
    let r = Session::connect().and_then(|s| f(&s));
    // SAFETY: balances the call above; every interface is dropped by now.
    unsafe { CoUninitialize() };
    r
}

/// The properties that `query` returns for each row of `wql`.
pub(crate) fn query(wql: &str, props: &'static [&'static str]) -> io::Result<Vec<Row>> {
    let wql = wql.to_string();
    with_wmi(READ_TIMEOUT, move |s| s.query(&wql, props))
}

fn error(e: windows::core::Error) -> io::Error {
    let hr = e.code().0 as u32;
    // E_ACCESSDENIED and WBEM_E_ACCESS_DENIED.
    let kind = if hr == 0x8007_0005 || hr == 0x8004_1003 {
        io::ErrorKind::PermissionDenied
    } else {
        io::ErrorKind::Other
    };
    io::Error::new(kind, format!("WMI error 0x{hr:08X}: {}", e.message()))
}

pub(crate) struct Session(IWbemServices);

impl Session {
    fn connect() -> io::Result<Self> {
        // SAFETY: COM is initialized on this thread; every argument is valid
        // for its call.
        unsafe {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(error)?;
            let none = BSTR::new();
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\CIMV2"),
                    &none,
                    &none,
                    &none,
                    WBEM_FLAG_CONNECT_USE_MAX_WAIT.0,
                    &none,
                    None::<&IWbemContext>,
                )
                .map_err(error)?;
            blanket(&services)?;
            Ok(Session(services))
        }
    }

    fn rows(&self, wql: &str) -> io::Result<Vec<IWbemClassObject>> {
        // SAFETY: the interfaces are live and the out-pointers valid.
        unsafe {
            let list: IEnumWbemClassObject = self
                .0
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from(wql),
                    WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                    None::<&IWbemContext>,
                )
                .map_err(error)?;
            blanket(&list)?;
            let mut out = Vec::new();
            loop {
                let mut one = [None];
                let mut n = 0u32;
                let hr = list.Next(READ_TIMEOUT.as_millis() as i32, &mut one, &mut n);
                hr.ok().map_err(error)?;
                if hr.0 == WBEM_S_TIMEDOUT.0 {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "WMI did not answer",
                    ));
                }
                match one[0].take() {
                    Some(o) if n == 1 => out.push(o),
                    _ => return Ok(out),
                }
            }
        }
    }

    pub(crate) fn query(&self, wql: &str, props: &[&str]) -> io::Result<Vec<Row>> {
        self.rows(wql)?
            .iter()
            .map(|o| {
                props
                    .iter()
                    .map(|&p| Ok((p.to_string(), get(o, p)?)))
                    .collect::<io::Result<_>>()
                    .map(Row)
            })
            .collect()
    }

    /// Changes `props` of the one object `wql` selects.
    pub(crate) fn update(&self, wql: &str, props: &[(&str, WmiValue)]) -> io::Result<()> {
        let rows = self.rows(wql)?;
        let [object] = rows.as_slice() else {
            return Err(io::Error::other(format!(
                "{} objects instead of one for `{wql}`",
                rows.len()
            )));
        };
        self.put(object, props, 1 /* WBEM_FLAG_UPDATE_ONLY */)
    }

    pub(crate) fn create(&self, class: &str, props: &[(&str, WmiValue)]) -> io::Result<()> {
        let mut object = None;
        // SAFETY: the interface is live and the out-pointer valid.
        let instance = unsafe {
            self.0
                .GetObject(
                    &BSTR::from(class),
                    WBEM_FLAG_RETURN_WBEM_COMPLETE,
                    None::<&IWbemContext>,
                    Some(&mut object),
                    None,
                )
                .map_err(error)?;
            object
                .ok_or_else(|| io::Error::other("WMI returned no class"))?
                .SpawnInstance(0)
                .map_err(error)?
        };
        self.put(&instance, props, 2 /* WBEM_FLAG_CREATE_ONLY */)
    }

    fn put(
        &self,
        object: &IWbemClassObject,
        props: &[(&str, WmiValue)],
        how: i32,
    ) -> io::Result<()> {
        for (name, value) in props {
            let v = match value {
                WmiValue::Null => VARIANT::default(),
                WmiValue::Bool(b) => VARIANT::from(*b),
                WmiValue::Number(n) => match i32::try_from(*n) {
                    Ok(n) => VARIANT::from(n),
                    Err(_) => VARIANT::from(n.to_string().as_str()),
                },
                WmiValue::Text(s) => VARIANT::from(s.as_str()),
            };
            // SAFETY: the interface is live; `v` outlives the call.
            unsafe { object.Put(&HSTRING::from(*name), 0, &v, 0) }.map_err(error)?;
        }
        // SAFETY: both interfaces are live.
        unsafe {
            self.0.PutInstance(
                object,
                WBEM_GENERIC_FLAG_TYPE(how),
                None::<&IWbemContext>,
                None,
            )
        }
        .map_err(error)
    }

    /// Deletes every object `wql` selects.
    pub(crate) fn delete(&self, wql: &str) -> io::Result<()> {
        for o in self.rows(wql)? {
            let WmiValue::Text(path) = get(&o, "__RELPATH")? else {
                return Err(io::Error::other("a WMI object without a path"));
            };
            // SAFETY: the interface is live.
            unsafe {
                self.0.DeleteInstance(
                    &BSTR::from(path.as_str()),
                    WBEM_FLAG_RETURN_WBEM_COMPLETE,
                    None::<&IWbemContext>,
                    None,
                )
            }
            .map_err(error)?;
        }
        Ok(())
    }
}

/// Sets the security of one interface of a proxy. It is per interface, so
/// `proxy` must be the one that is called, not a cast of it.
fn blanket(proxy: impl Param<IUnknown>) -> io::Result<()> {
    // SAFETY: `proxy` is a live proxy; the default identity is used.
    unsafe {
        CoSetProxyBlanket(
            proxy,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            None,
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )
    }
    .map_err(error)
}

fn get(object: &IWbemClassObject, name: &str) -> io::Result<WmiValue> {
    let mut v = VARIANT::default();
    // SAFETY: the interface is live and `v` is a valid out-pointer.
    unsafe { object.Get(&HSTRING::from(name), 0, &mut v, None, None) }.map_err(error)?;
    let vt = v.vt();
    Ok(if vt == VT_BOOL {
        WmiValue::Bool(bool::try_from(&v).map_err(error)?)
    } else if vt == VT_I4 {
        WmiValue::Number(u64::from(i32::try_from(&v).map_err(error)? as u32))
    } else if vt == VT_UI1 {
        WmiValue::Number(u64::try_from(&v).map_err(error)?)
    } else if vt == VT_BSTR {
        // SAFETY: `vt` says the union holds a BSTR.
        let s = unsafe { &v.Anonymous.Anonymous.Anonymous.bstrVal };
        WmiValue::Text(String::from_utf16_lossy(s))
    } else {
        WmiValue::Null
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::COINIT_APARTMENTTHREADED;

    const RAM: &str = "SELECT * FROM Win32_ComputerSystem";

    #[test]
    fn wmi_reads_every_kind_of_value() {
        let rows = query(
            RAM,
            &["TotalPhysicalMemory", "AutomaticManagedPagefile", "Name"],
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].number("TotalPhysicalMemory").unwrap() > 1 << 30);
        assert!(rows[0].flag("AutomaticManagedPagefile").is_some());
        assert!(!rows[0].text("Name").unwrap().is_empty());
    }

    #[test]
    fn wmi_bad_query_is_an_error() {
        assert!(query("SELECT * FROM Win32_NoSuchClass", &["X"]).is_err());
        assert!(query("nonsense", &["X"]).is_err());
    }

    #[test]
    fn wmi_works_from_an_sta_thread() {
        std::thread::spawn(|| {
            // SAFETY: a new thread; balanced below.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.unwrap();
            assert_eq!(query(RAM, &["Name"]).unwrap().len(), 1);
            // SAFETY: balances the call above.
            unsafe { CoUninitialize() };
        })
        .join()
        .unwrap();
    }
}
