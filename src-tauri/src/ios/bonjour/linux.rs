//! Avahi owns the multicast sockets. The entry group belongs to this D-Bus connection.
use gio::glib::{variant::ObjectPath, ToVariant, Variant};
use gio::{
    BusType, Cancellable, DBusCallFlags, DBusConnection, DBusMessage, DBusMessageFlags,
    DBusSendMessageFlags,
};

const AVAHI: &str = "org.freedesktop.Avahi";
const GROUP: &str = "org.freedesktop.Avahi.EntryGroup";

pub struct BonjourGuard {
    bus: DBusConnection,
    group: ObjectPath,
}

fn call(
    bus: &DBusConnection,
    path: &str,
    interface: &str,
    method: &str,
    args: Option<&Variant>,
) -> Option<Variant> {
    bus.call_sync(
        Some(AVAHI),
        path,
        interface,
        method,
        args,
        None,
        DBusCallFlags::NONE,
        1000,
        Cancellable::NONE,
    )
    .ok()
}

fn service(mac_id: &str, port: u16) -> Variant {
    // All interfaces and protocols, default domain and host. Avahi frames each TXT entry.
    let txt = vec![format!("id={mac_id}").into_bytes(), b"v=1".to_vec()];
    (
        -1i32,
        -1i32,
        0u32,
        mac_id,
        "_askhuman._tcp",
        "",
        "",
        port,
        txt,
    )
        .to_variant()
}

impl BonjourGuard {
    pub fn register(mac_id: &str, port: u16) -> Option<Self> {
        let bus = gio::bus_get_sync(BusType::System, Cancellable::NONE).ok()?;
        let (group,) = call(
            &bus,
            "/",
            "org.freedesktop.Avahi.Server",
            "EntryGroupNew",
            None,
        )?
        .get::<(ObjectPath,)>()?;
        // Own the group immediately so a failed AddService or Commit also frees it.
        let guard = Self { bus, group };
        call(
            &guard.bus,
            &guard.group,
            GROUP,
            "AddService",
            Some(&service(mac_id, port)),
        )?;
        call(&guard.bus, &guard.group, GROUP, "Commit", None)?;
        Some(guard)
    }

    pub fn is_registered(&self) -> bool {
        !self.bus.is_closed()
    }
}

impl Drop for BonjourGuard {
    fn drop(&mut self) {
        // Shutdown must not wait for Avahi or require a GLib main loop.
        let free = DBusMessage::new_method_call(Some(AVAHI), &self.group, Some(GROUP), "Free");
        free.set_flags(DBusMessageFlags::NO_REPLY_EXPECTED | DBusMessageFlags::NO_AUTO_START);
        if let Err(error) = self.bus.send_message(&free, DBusSendMessageFlags::NONE) {
            eprintln!("askhuman: cannot free Avahi entry group: {error}");
        }
    }
}

#[test]
fn avahi_service_has_the_expected_signature_and_unframed_txt_entries() {
    let args = service("host1", 48791);
    assert_eq!(args.type_().as_str(), "(iiussssqaay)");
    assert_eq!(args.child_value(3).str(), Some("host1"));
    assert_eq!(args.child_value(4).str(), Some("_askhuman._tcp"));
    assert_eq!(args.child_value(7).get::<u16>(), Some(48791));
    assert_eq!(
        args.child_value(8).get::<Vec<Vec<u8>>>().unwrap(),
        [b"id=host1".to_vec(), b"v=1".to_vec()]
    );
}
