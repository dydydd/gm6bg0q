use gtk::gio;
use gtk::glib::{Variant, prelude::ToVariant};

const BUS_NAME: &str = "org.kde.KWin";
const DBUS_NAME: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const DBUS_IFACE: &str = "org.freedesktop.DBus";
const PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
const MANAGER_IFACE: &str = "org.kde.KWin.InputDeviceManager";
const MANAGER_PATH: &str = "/org/kde/KWin/InputDevice";
const DEVICE_IFACE: &str = "org.kde.KWin.InputDevice";
const DEVICE_PATH_PREFIX: &str = "/org/kde/KWin/InputDevice/";
const DEVICE_NAME: &str = "UNIW0001:00 093A:0255 Touchpad";
const VENDOR: u32 = 2362;
const PRODUCT: u32 = 597;
const TIMEOUT_MS: i32 = 3000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DeviceProps {
    touchpad: Option<bool>,
    vendor: Option<u32>,
    product: Option<u32>,
    name: Option<String>,
    sys_name: Option<String>,
    enabled: Option<bool>,
}

impl DeviceProps {
    fn matches(&self, event: &str) -> bool {
        self.touchpad == Some(true)
            && self.vendor == Some(VENDOR)
            && self.product == Some(PRODUCT)
            && self.name.as_deref() == Some(DEVICE_NAME)
            && self.sys_name.as_deref() == Some(event)
            && self.enabled.is_some()
    }
}

fn is_event_name(name: &str) -> bool {
    name.strip_prefix("event")
        .is_some_and(|suffix| !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()))
}

fn inner_variant(value: &Variant) -> Result<Variant, String> {
    if value.type_().as_str() != "v" || value.n_children() != 1 {
        return Err("属性类型错误".to_string());
    }
    Ok(value.child_value(0))
}

fn parse_sys_names(value: &Variant) -> Result<Vec<String>, String> {
    if value.type_().as_str() != "as" {
        return Err("设备列表类型错误".to_string());
    }
    let mut names = Vec::with_capacity(value.n_children());
    for index in 0..value.n_children() {
        let name = value
            .child_value(index)
            .get::<String>()
            .ok_or_else(|| "设备名称格式错误".to_string())?;
        if !is_event_name(&name) {
            return Err(format!("非法设备名：{name}"));
        }
        names.push(name);
    }
    Ok(names)
}

fn parse_device_props(dict: &Variant) -> Result<DeviceProps, String> {
    if dict.type_().as_str() != "a{sv}" {
        return Err("设备属性类型错误".to_string());
    }
    let mut props = DeviceProps::default();
    for index in 0..dict.n_children() {
        let entry = dict.child_value(index);
        if entry.type_().as_str() != "{sv}" || entry.n_children() != 2 {
            return Err("设备属性项格式错误".to_string());
        }
        let key = entry
            .child_value(0)
            .get::<String>()
            .ok_or_else(|| "设备属性名格式错误".to_string())?;
        let value = inner_variant(&entry.child_value(1))?;
        match key.as_str() {
            "touchpad" => {
                props.touchpad = Some(
                    value
                        .get::<bool>()
                        .ok_or_else(|| "属性 touchpad 类型错误".to_string())?,
                );
            }
            "vendor" => {
                props.vendor = Some(
                    value
                        .get::<u32>()
                        .ok_or_else(|| "属性 vendor 类型错误".to_string())?,
                );
            }
            "product" => {
                props.product = Some(
                    value
                        .get::<u32>()
                        .ok_or_else(|| "属性 product 类型错误".to_string())?,
                );
            }
            "name" => {
                props.name = Some(
                    value
                        .get::<String>()
                        .ok_or_else(|| "属性 name 类型错误".to_string())?,
                );
            }
            "sysName" => {
                props.sys_name = Some(
                    value
                        .get::<String>()
                        .ok_or_else(|| "属性 sysName 类型错误".to_string())?,
                );
            }
            "enabled" => {
                props.enabled = Some(
                    value
                        .get::<bool>()
                        .ok_or_else(|| "属性 enabled 类型错误".to_string())?,
                );
            }
            _ => {}
        }
    }
    Ok(props)
}

fn session_bus() -> Result<gio::DBusConnection, String> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|error| format!("无法连接会话总线：{error}"))
}

fn call(
    connection: &gio::DBusConnection,
    destination: &str,
    path: &str,
    interface: &str,
    method: &str,
    parameters: Option<&Variant>,
) -> Result<Variant, String> {
    connection
        .call_sync(
            Some(destination),
            path,
            interface,
            method,
            parameters,
            None,
            gio::DBusCallFlags::NONE,
            TIMEOUT_MS,
            gio::Cancellable::NONE,
        )
        .map_err(|error| format!("D-Bus 调用失败（{method}）：{error}"))
}

fn first_child(reply: &Variant) -> Result<Variant, String> {
    if reply.type_().as_str().starts_with('(') && reply.n_children() == 1 {
        Ok(reply.child_value(0))
    } else {
        Err("D-Bus 响应格式错误".to_string())
    }
}

fn name_has_owner(connection: &gio::DBusConnection) -> Result<bool, String> {
    let parameters = (BUS_NAME,).to_variant();
    let reply = call(
        connection,
        DBUS_NAME,
        DBUS_PATH,
        DBUS_IFACE,
        "NameHasOwner",
        Some(&parameters),
    )?;
    first_child(&reply)?
        .get::<bool>()
        .ok_or_else(|| "服务状态响应异常".to_string())
}

fn name_owner(connection: &gio::DBusConnection) -> Result<String, String> {
    let parameters = (BUS_NAME,).to_variant();
    let reply = call(
        connection,
        DBUS_NAME,
        DBUS_PATH,
        DBUS_IFACE,
        "GetNameOwner",
        Some(&parameters),
    )?;
    first_child(&reply)?
        .get::<String>()
        .ok_or_else(|| "无法获取 KWin 服务所有者".to_string())
}

fn get_sys_names(
    connection: &gio::DBusConnection,
    destination: &str,
) -> Result<Vec<String>, String> {
    let parameters = (MANAGER_IFACE, "devicesSysNames").to_variant();
    let reply = call(
        connection,
        destination,
        MANAGER_PATH,
        PROPS_IFACE,
        "Get",
        Some(&parameters),
    )?;
    let value = inner_variant(&first_child(&reply)?)?;
    parse_sys_names(&value)
}

fn get_device_props(
    connection: &gio::DBusConnection,
    destination: &str,
    event: &str,
) -> Result<DeviceProps, String> {
    let path = format!("{DEVICE_PATH_PREFIX}{event}");
    let parameters = (DEVICE_IFACE,).to_variant();
    let reply = call(
        connection,
        destination,
        &path,
        PROPS_IFACE,
        "GetAll",
        Some(&parameters),
    )?;
    parse_device_props(&first_child(&reply)?)
}

fn find_unique_device(
    connection: &gio::DBusConnection,
    destination: &str,
    sys_names: &[String],
) -> Result<(String, DeviceProps), String> {
    let mut found: Option<(String, DeviceProps)> = None;
    for event in sys_names {
        let props = get_device_props(connection, destination, event)?;
        if props.matches(event) {
            if found.is_some() {
                return Err("匹配到多个触摸板设备".to_string());
            }
            found = Some((event.clone(), props));
        }
    }
    found.ok_or_else(|| "未找到匹配的触摸板设备".to_string())
}

/// 读取 KWin 中触摸板的 enabled 状态；非 KDE 会话返回 `Ok(None)`。
pub fn enabled() -> Result<Option<bool>, String> {
    let connection = session_bus()?;
    if !name_has_owner(&connection)? {
        if std::env::var_os("KDE_FULL_SESSION").is_some()
            || std::env::var("XDG_CURRENT_DESKTOP")
                .is_ok_and(|v| v.split(':').any(|p| p.eq_ignore_ascii_case("KDE")))
        {
            return Err("KDE 会话中的 KWin 暂不可用".into());
        }
        return Ok(None);
    }
    let owner = name_owner(&connection)?;
    let sys_names = get_sys_names(&connection, &owner)?;
    let (_event, props) = find_unique_device(&connection, &owner, &sys_names)?;
    props
        .enabled
        .map(Some)
        .ok_or_else(|| "触摸板 enabled 属性缺失".to_string())
}

fn set_parameters(on: bool) -> Variant {
    (DEVICE_IFACE, "enabled", on.to_variant()).to_variant()
}

/// 仅写入 KWin 中匹配触摸板的 enabled 属性，并在同一服务进程实例上回读验证。
pub fn set_enabled(on: bool) -> Result<(), String> {
    let connection = session_bus()?;
    if !name_has_owner(&connection)? {
        return Err("未找到 KWin 服务".to_string());
    }
    let owner = name_owner(&connection)?;
    let sys_names = get_sys_names(&connection, &owner)?;
    let (event, _) = find_unique_device(&connection, &owner, &sys_names)?;

    let path = format!("{DEVICE_PATH_PREFIX}{event}");
    let parameters = set_parameters(on);
    call(
        &connection,
        &owner,
        &path,
        PROPS_IFACE,
        "Set",
        Some(&parameters),
    )?;

    let after = get_device_props(&connection, &owner, &event)?;
    if !after.matches(&event) {
        return Err("触摸板设备已变更".to_string());
    }
    match after.enabled {
        Some(actual) if actual == on => Ok(()),
        _ => Err("触摸板设置未生效".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_one_boxed_boolean() {
        for on in [true, false] {
            let params = set_parameters(on);
            assert_eq!(params.type_().as_str(), "(ssv)");
            assert_eq!(params.child_value(1).str(), Some("enabled"));
            assert_eq!(
                inner_variant(&params.child_value(2)).unwrap().get::<bool>(),
                Some(on)
            );
        }
    }

    fn device_variant(
        touchpad: bool,
        vendor: u32,
        product: u32,
        name: &str,
        sys_name: &str,
        enabled: bool,
    ) -> Variant {
        let text = format!(
            "{{'touchpad': <{touchpad}>, 'vendor': <uint32 {vendor}>, \
             'product': <uint32 {product}>, 'name': <'{name}'>, \
             'sysName': <'{sys_name}'>, 'enabled': <{enabled}>}}"
        );
        Variant::parse(None, &text).expect("测试属性变体应可解析")
    }

    #[test]
    fn sys_names_validate_event_pattern() {
        let valid = Variant::parse(None, "['event0', 'event12']").unwrap();
        assert_eq!(
            parse_sys_names(&valid).unwrap(),
            vec!["event0".to_string(), "event12".to_string()]
        );

        for bad in [
            "['event']",
            "['eventx']",
            "['event1x']",
            "['']",
            "['mouse0']",
        ] {
            let value = Variant::parse(None, bad).unwrap();
            assert!(parse_sys_names(&value).is_err(), "应拒绝 {bad}");
        }

        let wrong_type = Variant::parse(None, "[1, 2]").unwrap();
        assert!(parse_sys_names(&wrong_type).is_err());
    }

    #[test]
    fn device_identity_exact_match() {
        let value = device_variant(true, VENDOR, PRODUCT, DEVICE_NAME, "event9", false);
        let props = parse_device_props(&value).unwrap();
        assert_eq!(props.enabled, Some(false));
        assert!(props.matches("event9"));
        assert!(!props.matches("event8"));
    }

    #[test]
    fn device_identity_rejects_mismatches() {
        let base = |touchpad, vendor, product, name: &str, sys: &str, enabled| {
            parse_device_props(&device_variant(
                touchpad, vendor, product, name, sys, enabled,
            ))
            .unwrap()
        };

        assert!(!base(false, VENDOR, PRODUCT, DEVICE_NAME, "event9", true).matches("event9"));
        assert!(!base(true, VENDOR + 1, PRODUCT, DEVICE_NAME, "event9", true).matches("event9"));
        assert!(!base(true, VENDOR, PRODUCT + 1, DEVICE_NAME, "event9", true).matches("event9"));
        assert!(
            !base(
                true,
                VENDOR,
                PRODUCT,
                "UNIW0001:00 093A:0255 Touchpad X",
                "event9",
                true
            )
            .matches("event9")
        );
        assert!(
            !base(
                true,
                VENDOR,
                PRODUCT,
                "uniw0001:00 093A:0255 Touchpad",
                "event9",
                true
            )
            .matches("event9")
        );
        assert!(!base(true, VENDOR, PRODUCT, DEVICE_NAME, "event10", true).matches("event9"));
    }

    #[test]
    fn device_props_require_enabled_and_correct_types() {
        let missing_enabled = Variant::parse(
            None,
            "{'touchpad': <true>, 'vendor': <uint32 2362>, \
             'product': <uint32 597>, \
             'name': <'UNIW0001:00 093A:0255 Touchpad'>, 'sysName': <'event9'>}",
        )
        .unwrap();
        let props = parse_device_props(&missing_enabled).unwrap();
        assert_eq!(props.enabled, None);
        assert!(!props.matches("event9"));

        let bad_type = Variant::parse(
            None,
            "{'touchpad': <true>, 'vendor': <true>, 'product': <uint32 597>, \
             'name': <'UNIW0001:00 093A:0255 Touchpad'>, 'sysName': <'event9'>, \
             'enabled': <true>}",
        )
        .unwrap();
        assert!(parse_device_props(&bad_type).is_err());

        let not_dict = Variant::parse(None, "true").unwrap();
        assert!(parse_device_props(&not_dict).is_err());
    }
}
