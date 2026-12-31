//! Native Linux status item. Re-register when GNOME Shell's watcher restarts.
use crate::{config, ConduitApplication};
use glib::{variant::ObjectPath, Variant};
use gtk::{gio, glib, prelude::*};
use std::collections::HashMap;
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const XML: &str = r#"<node>
<interface name="org.kde.StatusNotifierItem">
<property name="Category" type="s" access="read"/>
<property name="Id" type="s" access="read"/>
<property name="Title" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="IconName" type="s" access="read"/>
<property name="ItemIsMenu" type="b" access="read"/>
<property name="Menu" type="o" access="read"/>
<method name="Activate"><arg type="i"/><arg type="i"/></method>
<method name="SecondaryActivate"><arg type="i"/><arg type="i"/></method>
<method name="ContextMenu"><arg type="i"/><arg type="i"/></method>
</interface>
<interface name="com.canonical.dbusmenu">
<property name="Version" type="u" access="read"/>
<property name="TextDirection" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="IconThemePath" type="as" access="read"/>
<method name="GetLayout"><arg type="i"/><arg type="i"/><arg type="as"/><arg direction="out" type="u"/><arg direction="out" type="(ia{sv}av)"/></method>
<method name="GetGroupProperties"><arg type="ai"/><arg type="as"/><arg direction="out" type="a(ia{sv})"/></method>
<method name="Event"><arg type="i"/><arg type="s"/><arg type="v"/><arg type="u"/></method>
<method name="AboutToShow"><arg type="i"/><arg direction="out" type="b"/></method>
</interface></node>"#;

fn props(id: i32) -> HashMap<&'static str, Variant> {
    match id {
        0 => HashMap::from([("children-display", "submenu".to_variant())]),
        1..=3 => HashMap::from([
            (
                "label",
                ["Open Conduit", "Preferences", "Quit"][(id - 1) as usize].to_variant(),
            ),
            ("visible", true.to_variant()),
            ("enabled", true.to_variant()),
        ]),
        _ => HashMap::new(),
    }
}
fn layout(id: i32, depth: i32) -> Variant {
    let children: Vec<Variant> = if id == 0 && depth != 0 {
        (1..=3)
            .map(|child| (child, props(child), Vec::<Variant>::new()).to_variant())
            .collect()
    } else {
        vec![]
    };
    (1u32, (id, props(id), children)).to_variant()
}
impl std::fmt::Debug for Tray {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Tray")
    }
}
pub struct Tray {
    item: gio::RegistrationId,
    menu: gio::RegistrationId,
    unwatch: std::boxed::Box<dyn FnOnce()>,
}
impl Tray {
    pub fn unregister(self, bus: &gio::DBusConnection) {
        (self.unwatch)();
        let _ = bus.unregister_object(self.item);
        let _ = bus.unregister_object(self.menu);
    }
}
pub fn register(bus: &gio::DBusConnection, app: &ConduitApplication) -> Result<Tray, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let weak = app.downgrade();
    let item = bus
        .register_object(
            ITEM,
            &node.lookup_interface("org.kde.StatusNotifierItem").unwrap(),
        )
        .property(|_, _, _, _, p| match p {
            "Category" => "Communications".to_variant(),
            "Id" => config::APPLICATION_ID.to_variant(),
            "IconName" => format!("{}-tray-symbolic", config::APPLICATION_ID).to_variant(),
            "Title" => "Conduit".to_variant(),
            "Status" => "Active".to_variant(),
            "ItemIsMenu" => false.to_variant(),
            "Menu" => ObjectPath::try_from(MENU).unwrap().to_variant(),
            _ => unreachable!(),
        })
        .method_call(move |_, _, _, _, _, _, call| {
            call.return_value(None);
            if let Some(app) = weak.upgrade() {
                app.activate();
            }
        })
        .build()?;
    let weak = app.downgrade();
    let menu = bus
        .register_object(
            MENU,
            &node.lookup_interface("com.canonical.dbusmenu").unwrap(),
        )
        .property(|_, _, _, _, p| match p {
            "Version" => 3u32.to_variant(),
            "TextDirection" => "ltr".to_variant(),
            "Status" => "normal".to_variant(),
            "IconThemePath" => Vec::<String>::new().to_variant(),
            _ => unreachable!(),
        })
        .method_call(move |_, _, _, _, method, args, call| match method {
            "GetLayout" => call.return_value(Some(&layout(args.child_get(0), args.child_get(1)))),
            "GetGroupProperties" => {
                let mut ids = args.child_get::<Vec<i32>>(0);
                if ids.is_empty() {
                    ids = (0..=3).collect();
                }
                let group = ids
                    .into_iter()
                    .filter(|i| (0..=3).contains(i))
                    .map(|i| (i, props(i)))
                    .collect::<Vec<_>>();
                call.return_value(Some(&(group,).to_variant()));
            }
            "AboutToShow" => call.return_value(Some(&(false,).to_variant())),
            "Event" => {
                call.return_value(None);
                if args.child_get::<String>(1) != "clicked" {
                    return;
                }
                if let Some(app) = weak.upgrade() {
                    match args.child_get::<i32>(0) {
                        1 => app.activate(),
                        2 => {
                            app.activate();
                            gio::prelude::ActionGroupExt::activate_action(
                                &app,
                                "preferences",
                                None,
                            );
                        }
                        3 => gio::prelude::ActionGroupExt::activate_action(&app, "quit", None),
                        _ => {}
                    }
                }
            }
            _ => call.return_dbus_error(
                "org.freedesktop.DBus.Error.UnknownMethod",
                "Unsupported menu operation",
            ),
        })
        .build()?;
    let watcher = gio::bus_watch_name_on_connection(
        bus,
        WATCHER,
        gio::BusNameWatcherFlags::NONE,
        |bus, _, _| {
            bus.call(
                Some(WATCHER),
                "/StatusNotifierWatcher",
                WATCHER,
                "RegisterStatusNotifierItem",
                Some(&(ITEM,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                5000,
                None::<&gio::Cancellable>,
                |r| {
                    if let Err(e) = r {
                        eprintln!("Tray registration failed: {e}");
                    }
                },
            )
        },
        |_, _| {},
    );
    Ok(Tray {
        item,
        menu,
        unwatch: std::boxed::Box::new(move || gio::bus_unwatch_name(watcher)),
    })
}
#[test]
fn tray_menu_has_three_native_actions() {
    gio::DBusNodeInfo::for_xml(XML).unwrap();
    let menu = layout(0, -1);
    assert_eq!(menu.type_().as_str(), "(u(ia{sv}av))");
    assert_eq!(menu.child_value(1).child_value(2).n_children(), 3);
}
