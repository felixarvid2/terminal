//! Whether the desktop is light or dark: what xdg-desktop-portal says, in
//! COSMIC, GNOME, KDE and the others.

use std::time::Duration;

use futures::StreamExt;
use zbus::{Connection, Proxy, zvariant::{OwnedValue, Value}};

const SPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// Tells what it is now, and whenever it changes, for as long as `tell`
/// answers true. In a thread that sleeps in between.
pub fn watch(tell: impl Fn(bool) -> bool + Send + 'static) {
    let look = move || {
        let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
        // Without a portal the theme is the dark one.
        let _ = rt.block_on(follow(tell));
    };
    let _ = std::thread::Builder::new().name("desktop".into()).spawn(look);
}

async fn follow(tell: impl Fn(bool) -> bool) -> zbus::Result<()> {
    let bus = tokio::time::timeout(Duration::from_secs(5), Connection::session()).await.map_err(|_| zbus::Error::InvalidReply)??;
    let portal = Proxy::new(&bus, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", "org.freedesktop.portal.Settings").await?;
    // Before the question, so that nothing is missed in between.
    let mut changes = portal.receive_signal("SettingChanged").await?;
    // ReadOne is newer than Read, which puts the answer in one more box.
    let now: zbus::Result<OwnedValue> = match portal.call("ReadOne", &(SPACE, KEY)).await {
        Err(_) => portal.call("Read", &(SPACE, KEY)).await,
        ok => ok,
    };
    if !tell(now.is_ok_and(|v| light(&v))) {
        return Ok(());
    }
    while let Some(change) = changes.next().await {
        let body = change.body();
        let Ok((space, key, value)) = body.deserialize::<(&str, &str, Value)>() else { continue };
        if (space, key) == (SPACE, KEY) && !tell(light(&value)) {
            break;
        }
    }
    Ok(())
}

/// 0: no preference, 1: dark, 2: light.
fn light(value: &Value) -> bool {
    match value {
        Value::Value(inner) => light(inner),
        Value::U32(n) => *n == 2,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_portal_says() {
        assert!(light(&Value::U32(2)));
        assert!(light(&Value::Value(Box::new(Value::U32(2)))));
        assert!(!light(&Value::U32(0)) && !light(&Value::U32(1)));
        assert!(!light(&Value::from("light")));
    }
}
