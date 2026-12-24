//! What `blocking-call` reports, as data (ADR-0008): the functions, methods
//! and classes that block the worker's thread, and what each waits for. A
//! new entry is a line here, not code; `sea pkg audit` will share the
//! table, and `ocean.toml` extend it.
//!
//! Names are lowercase, as PHP compares them without case.

/// What a blocking call waits for; it decides the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Timer,
    Process,
    Network,
    Dns,
    Database,
    Lock,
    Mail,
}

impl Wait {
    /// Completes "it ...".
    #[must_use]
    pub const fn describe(self) -> &'static str {
        match self {
            Self::Timer => "sleeps",
            Self::Process => "waits for another process",
            Self::Network => "waits for the network",
            Self::Dns => "waits for a DNS lookup",
            Self::Database => "waits for the database",
            Self::Lock => "waits for a file lock another process may hold",
            Self::Mail => "waits for the mail transfer",
        }
    }
}

/// When a function blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// On every call.
    Always,
    /// When one of these arguments (position, name) is a literal network
    /// URL. A local file is left to the file driver's own rule; a
    /// non-literal argument cannot be proven to reach the network.
    NetworkUrl(&'static [(usize, &'static str)]),
}

/// A blocking function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    pub name: &'static str,
    pub when: When,
    pub wait: Wait,
}

const fn always(name: &'static str, wait: Wait) -> Function {
    Function {
        name,
        when: When::Always,
        wait,
    }
}

const fn on_url(name: &'static str, arguments: &'static [(usize, &'static str)]) -> Function {
    Function {
        name,
        when: When::NetworkUrl(arguments),
        wait: Wait::Network,
    }
}

const FILENAME: &[(usize, &str)] = &[(0, "filename")];

pub const FUNCTIONS: &[Function] = &[
    // Timers.
    always("sleep", Wait::Timer),
    always("usleep", Wait::Timer),
    always("time_nanosleep", Wait::Timer),
    always("time_sleep_until", Wait::Timer),
    // Processes: running one, or waiting for one to end.
    always("exec", Wait::Process),
    always("shell_exec", Wait::Process),
    always("system", Wait::Process),
    always("passthru", Wait::Process),
    always("proc_open", Wait::Process),
    always("proc_close", Wait::Process),
    always("popen", Wait::Process),
    always("pcntl_wait", Wait::Process),
    always("pcntl_waitpid", Wait::Process),
    // Network.
    always("curl_exec", Wait::Network),
    always("curl_multi_select", Wait::Network),
    always("stream_socket_client", Wait::Network),
    always("stream_socket_accept", Wait::Network),
    always("stream_select", Wait::Network),
    always("fsockopen", Wait::Network),
    always("pfsockopen", Wait::Network),
    always("socket_connect", Wait::Network),
    always("socket_accept", Wait::Network),
    always("socket_read", Wait::Network),
    always("socket_recv", Wait::Network),
    always("socket_recvfrom", Wait::Network),
    always("socket_select", Wait::Network),
    always("get_headers", Wait::Network),
    always("ftp_connect", Wait::Network),
    always("ftp_ssl_connect", Wait::Network),
    always("ftp_login", Wait::Network),
    always("ftp_get", Wait::Network),
    always("ftp_fget", Wait::Network),
    always("ftp_put", Wait::Network),
    always("ftp_fput", Wait::Network),
    always("ftp_append", Wait::Network),
    always("ftp_nlist", Wait::Network),
    always("ftp_rawlist", Wait::Network),
    always("ftp_mlsd", Wait::Network),
    always("ftp_delete", Wait::Network),
    always("ftp_rename", Wait::Network),
    always("ftp_mkdir", Wait::Network),
    always("ftp_rmdir", Wait::Network),
    always("ftp_chdir", Wait::Network),
    always("ftp_size", Wait::Network),
    always("ftp_mdtm", Wait::Network),
    always("ftp_exec", Wait::Network),
    always("ftp_raw", Wait::Network),
    // Locks held by another process.
    always("flock", Wait::Lock),
    // DNS.
    always("gethostbyname", Wait::Dns),
    always("gethostbynamel", Wait::Dns),
    always("gethostbyaddr", Wait::Dns),
    always("dns_get_record", Wait::Dns),
    always("dns_check_record", Wait::Dns),
    always("checkdnsrr", Wait::Dns),
    always("getmxrr", Wait::Dns),
    always("dns_get_mx", Wait::Dns),
    // Databases (procedural pgsql and mysqli).
    always("pg_connect", Wait::Database),
    always("pg_pconnect", Wait::Database),
    always("pg_query", Wait::Database),
    always("pg_query_params", Wait::Database),
    always("pg_prepare", Wait::Database),
    always("pg_execute", Wait::Database),
    always("pg_get_result", Wait::Database),
    always("mysqli_connect", Wait::Database),
    always("mysqli_real_connect", Wait::Database),
    always("mysqli_query", Wait::Database),
    always("mysqli_real_query", Wait::Database),
    always("mysqli_multi_query", Wait::Database),
    always("mysqli_execute_query", Wait::Database),
    always("mysqli_prepare", Wait::Database),
    always("mysqli_stmt_execute", Wait::Database),
    always("mysqli_next_result", Wait::Database),
    always("mysqli_store_result", Wait::Database),
    always("mysqli_begin_transaction", Wait::Database),
    always("mysqli_commit", Wait::Database),
    always("mysqli_rollback", Wait::Database),
    // Mail (sendmail or SMTP).
    always("mail", Wait::Mail),
    always("mb_send_mail", Wait::Mail),
    // File functions that reach the network through a URL.
    on_url("file_get_contents", FILENAME),
    on_url("file_put_contents", FILENAME),
    on_url("fopen", FILENAME),
    on_url("file", FILENAME),
    on_url("readfile", FILENAME),
    on_url("getimagesize", FILENAME),
    on_url("md5_file", FILENAME),
    on_url("sha1_file", FILENAME),
    on_url("hash_file", &[(1, "filename")]),
    on_url("copy", &[(0, "from"), (1, "to")]),
    on_url("simplexml_load_file", FILENAME),
    on_url("get_meta_tags", FILENAME),
];

/// A blocking method, matched on the class that declares it, so
/// subclasses are covered. Static methods too (`PDO::connect()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Method {
    pub class: &'static str,
    pub method: &'static str,
    pub wait: Wait,
}

const fn method(class: &'static str, method: &'static str) -> Method {
    Method {
        class,
        method,
        wait: Wait::Database,
    }
}

pub const METHODS: &[Method] = &[
    method("pdo", "connect"),
    method("pdo", "exec"),
    method("pdo", "query"),
    method("pdo", "prepare"),
    method("pdo", "begintransaction"),
    method("pdo", "commit"),
    method("pdo", "rollback"),
    method("pdostatement", "execute"),
    method("pdostatement", "fetch"),
    method("pdostatement", "fetchall"),
    method("pdostatement", "fetchcolumn"),
    method("pdostatement", "fetchobject"),
    method("pdostatement", "nextrowset"),
    method("mysqli", "real_connect"),
    method("mysqli", "query"),
    method("mysqli", "real_query"),
    method("mysqli", "multi_query"),
    method("mysqli", "execute_query"),
    method("mysqli", "prepare"),
    method("mysqli", "next_result"),
    method("mysqli", "store_result"),
    method("mysqli", "begin_transaction"),
    method("mysqli", "commit"),
    method("mysqli", "rollback"),
    method("mysqli_stmt", "execute"),
    method("mysqli_stmt", "get_result"),
    method("mysqli_stmt", "store_result"),
    method("mysqli_stmt", "fetch"),
    Method {
        class: "soapclient",
        method: "__soapcall",
        wait: Wait::Network,
    },
    Method {
        class: "soapclient",
        method: "__dorequest",
        wait: Wait::Network,
    },
];

/// Classes whose constructor connects, and what it waits for: a database
/// connection, or the WSDL a `SoapClient` fetches.
pub const CONNECTING_CLASSES: &[(&str, Wait)] = &[
    ("PDO", Wait::Database),
    ("mysqli", Wait::Database),
    ("SoapClient", Wait::Network),
];

/// Classes whose constructor opens a file, which blocks when one of these
/// arguments (position, name) is a literal network URL.
pub const OPENING_CLASSES: &[(&str, &[(usize, &str)])] = &[("SplFileObject", FILENAME)];

/// The blocking method `class::method` resolves to, `class` being the
/// declaring class or one of its subclasses, as `is_instance_of` tells.
pub fn method_of(
    class: &[u8],
    method: &[u8],
    is_instance_of: impl Fn(&[u8], &[u8]) -> bool,
) -> Option<&'static Method> {
    METHODS.iter().find(|entry| {
        entry.method.as_bytes().eq_ignore_ascii_case(method)
            && is_instance_of(class, entry.class.as_bytes())
    })
}

/// URL schemes that reach the network through PHP's stream wrappers.
const NETWORK_SCHEMES: &[&str] = &["http://", "https://", "ftp://", "ftps://"];

/// The entry for a function name, compared as PHP does (without case).
#[must_use]
pub fn function(name: &[u8]) -> Option<&'static Function> {
    FUNCTIONS
        .iter()
        .find(|function| function.name.as_bytes().eq_ignore_ascii_case(name))
}

/// Whether `value` is a URL PHP would open over the network.
#[must_use]
pub fn is_network_url(value: &[u8]) -> bool {
    NETWORK_SCHEMES.iter().any(|scheme| {
        value
            .get(..scheme.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(scheme.as_bytes()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_lowercase() {
        for (index, function) in FUNCTIONS.iter().enumerate() {
            assert_eq!(function.name, function.name.to_ascii_lowercase());
            assert!(
                FUNCTIONS[..index]
                    .iter()
                    .all(|other| other.name != function.name),
                "listed twice: {}",
                function.name
            );
        }
        for (index, target) in METHODS.iter().enumerate() {
            assert_eq!(
                (target.class, target.method),
                (
                    target.class.to_ascii_lowercase().as_str(),
                    target.method.to_ascii_lowercase().as_str()
                )
            );
            assert!(
                METHODS[..index].iter().all(|other| other != target),
                "listed twice: {}::{}",
                target.class,
                target.method
            );
        }
    }

    #[test]
    fn looks_names_up_without_case() {
        assert_eq!(
            function(b"SHELL_EXEC").map(|function| function.wait),
            Some(Wait::Process)
        );
        assert_eq!(
            function(b"copy").map(|function| function.when),
            Some(When::NetworkUrl(&[(0, "from"), (1, "to")]))
        );
        assert!(function(b"strlen").is_none());
    }

    #[test]
    fn recognises_network_urls_only() {
        assert!(is_network_url(b"https://example.com/"));
        assert!(is_network_url(b"HTTP://example.com/"));
        assert!(is_network_url(b"ftp://files.example.com/a"));
        assert!(!is_network_url(b"/etc/hosts"));
        assert!(!is_network_url(b"php://memory"));
        assert!(!is_network_url(b"file:///tmp/a"));
        assert!(!is_network_url(b"http"));
    }
}
