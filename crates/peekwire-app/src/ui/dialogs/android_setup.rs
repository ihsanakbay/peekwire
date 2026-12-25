//! The window that explains how the apps of an Android emulator with Google Play come to trust
//! Peekwire's certificate.

use rune::{El, col, row, text};
use rune_kit::{Dialog, Kit};

use crate::{
    app::{Peekwire, SimulatorStatus},
    simulator::Device,
    ui::request_action::copy_button,
};

const SECURITY_CONFIG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <debug-overrides>
        <trust-anchors>
            <certificates src="user" />
        </trust-anchors>
    </debug-overrides>
</network-security-config>"#;
const MANIFEST_ATTRIBUTE: &str = r#"android:networkSecurityConfig="@xml/network_security_config""#;

impl Peekwire {
    /// Whether an emulator is connected whose certificates only the user can change.
    pub fn has_android_setup(&self) -> bool {
        self.devices_to_set_up().next().is_some()
    }

    /// Whether the user has yet to do that: no app on such an emulator accepted the certificate.
    pub fn needs_android_setup(&self) -> bool {
        self.devices_to_set_up()
            .any(|it| !self.trusting_devices.contains(&it.udid))
    }

    /// Whether that is the case for the emulator `device`.
    pub fn is_to_set_up(&self, device: &str) -> bool {
        self.devices_to_set_up().any(|it| it.udid == device)
    }

    fn devices_to_set_up(&self) -> impl Iterator<Item = &Device> {
        let devices = match &self.simulator {
            SimulatorStatus::Connected { devices } => devices.as_slice(),
            _ => &[],
        };
        devices.iter().filter(|it| it.needs_setup)
    }

    pub fn open_android_setup(&mut self) {
        self.shows_android_setup = true;
    }
}

pub fn android_setup_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let content = col()
        .w_full()
        .gap(20.)
        .child(paragraph(
            "An emulator with Google Play does not let Peekwire install its certificate. Until you \
             do these steps, apps on it cannot open https addresses while Peekwire is connected.",
            kit,
        ))
        .child(step(
            "1. Install the certificate in the emulator",
            "Search for “CA certificate” in the emulator's Settings, open it and choose CA \
             Certificate again. Then choose Install Anyway and pick peekwire.crt.",
            kit,
        ))
        .child(
            step(
                "2. Let your app accept it",
                "Save this as res/xml/network_security_config.xml. It only changes debug builds. \
                 With such a file Android ignores usesCleartextTraffic. If your app opens http \
                 addresses, also add <base-config cleartextTrafficPermitted=\"true\" /> to it. That \
                 line counts for release builds too, so take it out again before you publish.",
                kit,
            )
            .child(code(state, "copy-security-config", SECURITY_CONFIG, kit)),
        )
        .child(
            step(
                "3. Name the file in AndroidManifest.xml",
                "Add this to the <application> tag, then run your app again.",
                kit,
            )
            .child(code(state, "copy-manifest", MANIFEST_ATTRIBUTE, kit)),
        )
        .child(paragraph(
            "None of this is needed for an emulator with a “Google APIs” system image: there \
             Peekwire installs the certificate itself, for all apps.",
            kit,
        ));
    Dialog::new("android-setup", "Set Up Android")
        .open(state.shows_android_setup)
        .width(560.)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(content)
        .on_close(|state: &mut Peekwire| state.shows_android_setup = false)
        .build(kit, overlays);
}

pub fn step(title: &str, explanation: &str, kit: &Kit) -> El {
    col()
        .w_full()
        .gap(6.)
        .child(text(title).font(kit.ty.ui_medium).color(kit.c.text_base))
        .child(paragraph(explanation, kit))
}

pub fn paragraph(content: &str, kit: &Kit) -> El {
    text(content)
        .font(kit.ty.text_small)
        .color(kit.c.text_muted)
        .wrap()
        .w_full()
}

pub fn code(state: &Peekwire, key: &'static str, content: impl Into<String>, kit: &Kit) -> El {
    let content = content.into();
    let copied = content.clone();
    let copy = copy_button(
        state,
        key,
        "Copy",
        move |state, tx| state.copy(key, copied.clone(), tx),
        kit,
    );
    row()
        .w_full()
        .items_start()
        .gap(8.)
        .px(12.)
        .py(8.)
        .radius(kit.radius.md)
        .fill(kit.c.bg_deep)
        .border(1., kit.c.border_muted)
        .child(
            text(content)
                .font(kit.ty.mono)
                .color(kit.c.text_base)
                .wrap()
                .grow(1.)
                .min_w(0.),
        )
        .child(copy.build(kit).key(key))
}
