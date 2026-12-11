use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_ulong},
    io,
    os::unix::ffi::OsStrExt,
    ptr::{self, NonNull},
    slice,
};

use crate::{
    database::{Cell, DatabaseSession, ResultEvent},
    store::{Password, Profile, Transport, hex},
};

#[repr(C)]
struct MysqlHandle {
    _opaque: [u8; 0],
}

#[repr(C)]
struct MysqlResult {
    _opaque: [u8; 0],
}

unsafe extern "C" {
    fn mysql_init(handle: *mut MysqlHandle) -> *mut MysqlHandle;
    fn mysql_close(handle: *mut MysqlHandle);
    fn mysql_real_query(handle: *mut MysqlHandle, query: *const c_char, length: c_ulong) -> c_int;
    fn mysql_use_result(handle: *mut MysqlHandle) -> *mut MysqlResult;
    fn mysql_next_result(handle: *mut MysqlHandle) -> c_int;
    fn mysql_errno(handle: *mut MysqlHandle) -> c_uint;
    fn mysql_error(handle: *mut MysqlHandle) -> *const c_char;
    fn mysql_field_count(handle: *mut MysqlHandle) -> c_uint;
    fn mysql_affected_rows(handle: *mut MysqlHandle) -> u64;
    fn mysql_fetch_row(result: *mut MysqlResult) -> *mut *mut c_char;
    fn mysql_fetch_lengths(result: *mut MysqlResult) -> *mut c_ulong;
    fn mysql_free_result(result: *mut MysqlResult);
    fn dbzed_mysql_column_name(result: *mut MysqlResult, index: c_uint) -> *const c_char;
    fn dbzed_mysql_connect(
        handle: *mut MysqlHandle,
        host: *const c_char,
        port: c_uint,
        user: *const c_char,
        database: *const c_char,
        password: *const c_char,
        ca_path: *const c_char,
        socket_path: *const c_char,
    ) -> c_int;
}

pub struct MysqlSession {
    handle: NonNull<MysqlHandle>,
}

impl MysqlSession {
    pub fn connect(profile: &Profile, password: &Password) -> Result<Self, String> {
        let host = c_string(profile.host.as_bytes(), "Host")?;
        let user = c_string(profile.user.as_bytes(), "User")?;
        let database = c_string(profile.database.as_bytes(), "Database")?;
        let (ca_path, socket_path) = match &profile.transport {
            Transport::VerifiedTls(path) => (
                Some(c_string(path.as_os_str().as_bytes(), "CA path")?),
                None,
            ),
            Transport::Socket(path) => (
                None,
                Some(c_string(path.as_os_str().as_bytes(), "Socket path")?),
            ),
            Transport::Loopback => (None, None),
        };
        let handle = NonNull::new(unsafe { mysql_init(ptr::null_mut()) })
            .ok_or("MySQL could not allocate a connection.")?;
        let session = Self { handle };
        let connected = unsafe {
            dbzed_mysql_connect(
                handle.as_ptr(),
                host.as_ptr(),
                profile.port.into(),
                user.as_ptr(),
                database.as_ptr(),
                password.as_ptr(),
                ca_path.as_ref().map_or(ptr::null(), |path| path.as_ptr()),
                socket_path
                    .as_ref()
                    .map_or(ptr::null(), |path| path.as_ptr()),
            )
        };
        if connected == 0 {
            let detail = session.error();
            let hint = match unsafe { mysql_errno(handle.as_ptr()) } {
                1045 => " Check the MySQL username, password and account grants.",
                1049 => " Check the configured database name.",
                2026 | 2061 => {
                    " Check the TLS certificate, CA path, server hostname and authentication settings."
                }
                _ => " Check that MySQL is running and the configured address is reachable.",
            };
            return Err(format!(
                "Could not connect to {}. {detail}{hint}",
                profile.name
            ));
        }
        Ok(session)
    }

    fn error(&self) -> String {
        let handle = self.handle.as_ptr();
        let code = unsafe { mysql_errno(handle) };
        let message = unsafe { CStr::from_ptr(mysql_error(handle)) }.to_string_lossy();
        format!("MySQL error {code}: {message}")
    }

    fn execution_error(&self) -> String {
        match unsafe { mysql_errno(self.handle.as_ptr()) } {
            2006 | 2013 | 2055 => format!(
                "{} The connection was lost and the outcome may be unknown.",
                self.error()
            ),
            _ => self.error(),
        }
    }

    fn fetch_result(
        &self,
        field_count: c_uint,
        limit: u64,
        emit: &mut dyn FnMut(ResultEvent) -> io::Result<()>,
    ) -> Result<(), String> {
        let handle = self.handle.as_ptr();
        let result = NonNull::new(unsafe { mysql_use_result(handle) })
            .map(ResultHandle)
            .ok_or_else(|| self.execution_error())?;
        let raw_result = result.0.as_ptr();
        let columns = (0..field_count)
            .map(|index| {
                let name = unsafe { dbzed_mysql_column_name(raw_result, index) };
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        emit(ResultEvent::Columns(columns)).map_err(output_error)?;

        let mut row_count = 0;
        loop {
            let row = unsafe { mysql_fetch_row(raw_result) };
            if row.is_null() {
                break;
            }
            row_count += 1;
            if row_count <= limit {
                // libmysqlclient owns both arrays until the next fetch or result free.
                let lengths = unsafe {
                    slice::from_raw_parts(mysql_fetch_lengths(raw_result), field_count as usize)
                };
                let values = unsafe { slice::from_raw_parts(row, field_count as usize) };
                let cells = values
                    .iter()
                    .zip(lengths)
                    .map(|(&value, &length)| {
                        if value.is_null() {
                            Cell::Null
                        } else {
                            let bytes =
                                unsafe { slice::from_raw_parts(value.cast(), length as usize) };
                            match std::str::from_utf8(bytes) {
                                Ok(text) => Cell::Text(text.to_owned()),
                                Err(_) => {
                                    let displayed = bytes.len().min(50);
                                    let suffix = if displayed < bytes.len() { "…" } else { "" };
                                    Cell::Text(format!("0x{}{suffix}", hex(&bytes[..displayed])))
                                }
                            }
                        }
                    })
                    .collect();
                emit(ResultEvent::Row(cells)).map_err(output_error)?;
            }
        }
        if unsafe { mysql_errno(handle) } != 0 {
            return Err(self.execution_error());
        }
        emit(ResultEvent::RowsComplete { row_count }).map_err(output_error)
    }
}

impl DatabaseSession for MysqlSession {
    fn execute(
        &mut self,
        sql: &str,
        display_row_limit: u64,
        emit: &mut dyn FnMut(ResultEvent) -> io::Result<()>,
    ) -> Result<(), String> {
        let handle = self.handle.as_ptr();
        if unsafe { mysql_real_query(handle, sql.as_ptr().cast(), sql.len() as c_ulong) } != 0 {
            return Err(self.execution_error());
        }
        loop {
            let field_count = unsafe { mysql_field_count(handle) };
            if field_count == 0 {
                let affected_rows = unsafe { mysql_affected_rows(handle) };
                emit(ResultEvent::CommandComplete { affected_rows }).map_err(output_error)?;
            } else {
                self.fetch_result(field_count, display_row_limit, emit)?;
            }
            match unsafe { mysql_next_result(handle) } {
                -1 => return Ok(()),
                0 => continue,
                _ => return Err(self.execution_error()),
            }
        }
    }

    fn inspect_schema(
        &mut self,
        table: Option<&str>,
        display_row_limit: u64,
        emit: &mut dyn FnMut(ResultEvent) -> io::Result<()>,
    ) -> Result<(), String> {
        let sql = match table {
            Some(table) => format!("SHOW COLUMNS FROM `{}`", table.replace('`', "``")),
            None => "SHOW FULL TABLES".to_owned(),
        };
        self.execute(&sql, display_row_limit, emit)
    }
}

impl Drop for MysqlSession {
    fn drop(&mut self) {
        unsafe { mysql_close(self.handle.as_ptr()) };
    }
}

struct ResultHandle(NonNull<MysqlResult>);

impl Drop for ResultHandle {
    fn drop(&mut self) {
        unsafe { mysql_free_result(self.0.as_ptr()) };
    }
}

fn c_string(value: &[u8], field: &str) -> Result<CString, String> {
    CString::new(value).map_err(|_| format!("{field} contains a NUL byte."))
}

fn output_error(error: io::Error) -> String {
    format!("Write query output: {error}")
}
