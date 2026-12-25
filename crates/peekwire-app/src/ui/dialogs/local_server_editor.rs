//! The dialog that makes and changes the servers on this Mac that Peekwire stands in for.

use hudsucker::hyper::Uri;
use rune::{El, TextEdit, row};
use rune_kit::{Field, Kit, TextInput};

use crate::{app::Peekwire, saved::local_servers::LocalServer};

use super::form::EditorDialog;

/// What a new one starts with.
const PORT: u16 = 9300;

#[derive(Default)]
pub struct LocalServerEditor {
    pub is_open: bool,
    /// The place in the list of the server that is changed. `None` makes a new one.
    index: Option<usize>,
    is_on: bool,
    port: TextEdit,
    server: TextEdit,
}

impl LocalServerEditor {
    fn new(server: &LocalServer, index: Option<usize>) -> Self {
        Self {
            is_open: true,
            index,
            is_on: server.is_on,
            port: TextEdit::new(server.port.to_string()),
            server: TextEdit::new(server.server.to_string().trim_end_matches('/')),
        }
    }

    fn port(&self) -> Option<u16> {
        self.port.text.trim().parse().ok().filter(|port| *port > 0)
    }

    /// The address without a path, because the app's own paths are passed on.
    fn server(&self) -> Option<Uri> {
        let uri: Uri = self.server.text.trim().parse().ok()?;
        let is_web = matches!(uri.scheme_str(), Some("http" | "https"));
        let has_path = !matches!(uri.path(), "" | "/") || uri.query().is_some();
        (is_web && !has_path && uri.host().is_some_and(|host| !host.is_empty())).then_some(uri)
    }

    /// Whether the server is at a port where Peekwire answers itself, for this server or for one of
    /// `servers`. Requests could go round in circles then.
    fn is_circular(&self, servers: &[LocalServer]) -> bool {
        let Some(server) = self.server() else {
            return false;
        };
        let is_here = ["localhost", "127.0.0.1", "0.0.0.0"].iter().any(|it| {
            server
                .host()
                .is_some_and(|host| host.eq_ignore_ascii_case(it))
        });
        let default_port = if server.scheme_str() == Some("https") {
            443
        } else {
            80
        };
        let port = server.port_u16().unwrap_or(default_port);
        let mut others = servers.iter().enumerate();
        is_here
            && (self.port() == Some(port)
                || others.any(|(index, it)| Some(index) != self.index && it.port == port))
    }

    /// What the fields say, or `None` while they make no sense next to `servers`.
    fn local_server(&self, servers: &[LocalServer]) -> Option<LocalServer> {
        if self.is_circular(servers) {
            return None;
        }
        Some(LocalServer {
            is_on: self.is_on,
            port: self.port()?,
            server: self.server()?,
        })
    }
}

impl Peekwire {
    pub fn new_local_server(&mut self) {
        let servers = self.local_servers.list();
        // The first port that no other one has.
        let port = (PORT..).find(|port| servers.iter().all(|it| it.port != *port));
        let server = LocalServer {
            is_on: true,
            port: port.unwrap_or(PORT),
            server: Uri::from_static("http://localhost:3000"),
        };
        drop(servers);
        self.local_server_editor = LocalServerEditor::new(&server, None);
    }

    pub fn edit_local_server(&mut self, index: usize) {
        let editor = LocalServerEditor::new(&self.local_servers.list()[index], Some(index));
        self.local_server_editor = editor;
    }

    pub fn save_local_server(&mut self) {
        let server = self
            .local_server_editor
            .local_server(&self.local_servers.list());
        let Some(server) = server else {
            return;
        };
        let index = self.local_server_editor.index;
        self.update_local_servers(|servers| match index {
            Some(index) => servers[index] = server,
            None => servers.push(server),
        });
        self.close_local_server_editor();
    }

    fn close_local_server_editor(&mut self) {
        self.local_server_editor = LocalServerEditor::default();
    }
}

pub fn local_server_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let editor = &state.local_server_editor;
    let servers = state.local_servers.list();
    let port_error = editor.port().is_none().then_some("1 to 65535");
    let port = TextInput::new(&editor.port)
        .label("Port")
        .width(None)
        .invalid(port_error.is_some())
        .on_edit(|state: &mut Peekwire| &mut state.local_server_editor.port)
        .build(kit)
        .key("local-server-port");
    let server_error = if editor.is_circular(&servers) {
        Some("Peekwire itself answers at this port")
    } else {
        (!editor.server.text.is_empty() && editor.server().is_none())
            .then_some("Start with http:// or https:// and leave out the path")
    };
    let server = TextInput::new(&editor.server)
        .label("Server")
        .placeholder("http://localhost:3000")
        .width(None)
        .invalid(server_error.is_some())
        .on_edit(|state: &mut Peekwire| &mut state.local_server_editor.server)
        .build(kit)
        .key("local-server-address");
    let hint = match editor.port() {
        Some(port) => format!("Apps reach it at http://localhost:{port}"),
        None => "Apps reach it at this port".to_string(),
    };
    let content = row()
        .w_full()
        .items_start()
        .gap(8.)
        .child(
            Field::new()
                .label("Port")
                .control(port)
                .error_opt(port_error)
                .build(kit)
                .w(110.),
        )
        .child(
            Field::new()
                .label("Server on this Mac")
                .control(server)
                .suffix(hint)
                .error_opt(server_error)
                .build(kit)
                .shrink()
                .min_w(0.),
        );
    EditorDialog {
        key: "local-server",
        title: match editor.index {
            Some(_) => "Edit Local Server",
            None => "New Local Server",
        },
        is_open: editor.is_open,
        can_save: editor.local_server(&servers).is_some(),
        save: Peekwire::save_local_server,
        close: Peekwire::close_local_server_editor,
    }
    .build(content, Vec::new(), kit, overlays);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(port: &str, server: &str) -> LocalServerEditor {
        LocalServerEditor {
            port: TextEdit::new(port),
            server: TextEdit::new(server),
            ..LocalServerEditor::default()
        }
    }

    #[test]
    fn takes_a_port_and_an_address_without_a_path() {
        assert!(
            editor("9300", "http://localhost:3000")
                .local_server(&[])
                .is_some()
        );
        assert!(
            editor("9300", "https://localhost:3000/")
                .local_server(&[])
                .is_some()
        );
        assert!(
            editor("0", "http://localhost:3000")
                .local_server(&[])
                .is_none()
        );
        assert!(
            editor("70000", "http://localhost:3000")
                .local_server(&[])
                .is_none()
        );
        assert!(editor("9300", "localhost:3000").local_server(&[]).is_none());
        assert!(
            editor("9300", "http://localhost:3000/api")
                .local_server(&[])
                .is_none()
        );
    }

    #[test]
    fn refuses_a_server_that_peekwire_stands_in_for_itself() {
        let other = LocalServer {
            is_on: true,
            port: 9300,
            server: Uri::from_static("http://localhost:3000"),
        };
        let others = [other];

        assert!(editor("9301", "http://localhost:9301").is_circular(&[]));
        assert!(editor("80", "http://127.0.0.1").is_circular(&[]));
        assert!(editor("9301", "http://localhost:9300").is_circular(&others));
        assert!(!editor("9301", "http://localhost:3000").is_circular(&others));
        assert!(!editor("9301", "http://example.com:9301").is_circular(&others));
        // One that is moved leaves its port.
        let moved = LocalServerEditor {
            index: Some(0),
            ..editor("9301", "http://localhost:9300")
        };
        assert!(!moved.is_circular(&others));
    }
}
