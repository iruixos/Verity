// Window activation is always a user request. Match only identifiers the Rust
// worker has associated with this installation, never just a window title.
#include "shell.h"
#include <QDBusArgument>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QLocalSocket>
#include <QSocketNotifier>
#include <QUuid>
#include <sys/socket.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <utility>
#if QT_CONFIG(xcb)
#include <xcb/xcb.h>
#endif

using namespace ui;
namespace {
using Reply = std::function<void(const QDBusMessage &)>;
using Result = std::function<void(bool)>;
void request(QObject *context, const QString &service, const QString &path,
             const QString &interface, const QString &method, QVariantList args,
             const Reply &done) {
  auto call = QDBusMessage::createMethodCall(service, path, interface, method);
  call.setAutoStartService(false);
  call.setArguments(args);
  auto w = new QDBusPendingCallWatcher(
      QDBusConnection::sessionBus().asyncCall(call, 450), context);
  QObject::connect(w, &QDBusPendingCallWatcher::finished, context, [w, done] {
    w->deleteLater();
    done(w->reply());
  });
}
bool success(const QDBusMessage &reply) {
  return reply.type() == QDBusMessage::ReplyMessage;
}
QVariant first(const QDBusMessage &reply) {
  return success(reply) ? reply.arguments().value(0) : QVariant();
}

bool plasmaWayland() {
  return qApp->platformName().startsWith("wayland") &&
         qEnvironmentVariable("XDG_CURRENT_DESKTOP")
             .split(':')
             .contains("KDE", Qt::CaseInsensitive);
}

// KWin's Window Runner can switch to a Wayland window without a new process.
// Only "0_{uuid}" means activate. Never forward another runner action.
void kwin(QObject *owner, const QString &app, const QSet<int> &pids,
          const Result &done) {
  request(
      owner, "org.kde.KWin", "/WindowsRunner", "org.kde.krunner1", "Match",
      {app}, [=](const QDBusMessage &reply) {
        const auto data = first(reply);
        if (data.userType() != qMetaTypeId<QDBusArgument>() ||
            (reply.signature() != "a(sssida{sv})" &&
             reply.signature() != "a(sssuda{sv})")) {
          done(false);
          return;
        }
        const auto list = data.value<QDBusArgument>();
        QStringList ids;
        list.beginArray();
        for (int n = 0; !list.atEnd() && n < 32; ++n) {
          QString id, title, icon;
          double relevance;
          QVariantMap extra;
          list.beginStructure();
          list >> id >> title >> icon;
          (void)list.asVariant(); // Ignore the rank.
          list >> relevance >> extra;
          list.endStructure();
          const QUuid uuid(id.mid(2));
          if (!uuid.isNull() && id == "0_" + uuid.toString() && ids.size() < 10)
            ids << id;
        }
        list.endArray();
        if (ids.isEmpty()) {
          done(false);
          return;
        }
        auto remaining = std::make_shared<int>(ids.size());
        for (auto id : ids)
          request(
              owner, "org.kde.KWin", "/KWin", "org.kde.KWin", "getWindowInfo",
              {id.mid(2)}, [=](const QDBusMessage &answer) {
                if (!*remaining)
                  return;
                const auto info = qdbus_cast<QVariantMap>(first(answer));
                const auto cls =
                    info.value("resourceClass").toString().toLower();
                const bool identity =
                    cls == app.toLower() ||
                    cls == "org.iruixos." + app.toLower() ||
                    cls == "org.iruixos.verity." + app.toLower() ||
                    cls == "iruixos_" + app.toLower() ||
                    cls == "iruixos_" + app.toLower() + "_beta" ||
                    (app == "LinkWatch" && cls == "org.iruixos.linkwatch.beta");
                if (identity && pids.contains(info.value("pid").toInt()) &&
                    info.value("uuid").toString() == id.mid(2) &&
                    info.value("type", -1).toInt() == 0 &&
                    !info.value("hasTransientParent").toBool()) {
                  *remaining = 0;
                  request(owner, "org.kde.KWin", "/WindowsRunner",
                          "org.kde.krunner1", "Run", {id, QString()},
                          [=](const QDBusMessage &r) { done(success(r)); });
                } else if (--*remaining == 0) {
                  done(false);
                }
              });
      });
}

// EWMH on X11. Batch the property requests so window count does not
// translate to a round trip per window. The WM retains focus policy.
bool x11(const QSet<int> &pids) {
#if QT_CONFIG(xcb)
  auto native = qApp->nativeInterface<QNativeInterface::QX11Application>();
  if (!native)
    return false;
  auto c = native->connection();
  auto atom = [c](const QByteArray &name) {
    auto reply = xcb_intern_atom_reply(
        c, xcb_intern_atom(c, 1, name.size(), name.constData()), nullptr);
    const xcb_atom_t value = reply ? reply->atom : xcb_atom_t(XCB_ATOM_NONE);
    free(reply);
    return value;
  };
  const auto list = atom("_NET_CLIENT_LIST_STACKING"),
             pid = atom("_NET_WM_PID"), activate = atom("_NET_ACTIVE_WINDOW");
  if (!list || !pid || !activate)
    return false;
  for (auto screen = xcb_setup_roots_iterator(xcb_get_setup(c)); screen.rem;
       xcb_screen_next(&screen)) {
    const auto root = screen.data->root;
    auto entries = xcb_get_property_reply(
        c, xcb_get_property(c, 0, root, list, XCB_ATOM_WINDOW, 0, 4096),
        nullptr);
    if (!entries)
      continue;
    QList<QPair<xcb_window_t, xcb_get_property_cookie_t>> queries;
    if (entries->format == 32 && entries->type == XCB_ATOM_WINDOW) {
      auto values =
          static_cast<xcb_window_t *>(xcb_get_property_value(entries));
      for (int j = int(entries->value_len) - 1; j >= 0; --j)
        queries << qMakePair(
            values[j],
            xcb_get_property(c, 0, values[j], pid, XCB_ATOM_CARDINAL, 0, 1));
    }
    free(entries);
    xcb_window_t target = XCB_WINDOW_NONE;
    for (const auto &item : std::as_const(queries)) {
      auto info = xcb_get_property_reply(c, item.second, nullptr);
      if (!info)
        continue;
      if (!target && info->format == 32 && info->type == XCB_ATOM_CARDINAL &&
          info->value_len == 1 &&
          pids.contains(
              int(*static_cast<uint32_t *>(xcb_get_property_value(info)))))
        target = item.first;
      free(info);
    }
    if (target) {
      xcb_client_message_event_t event{};
      event.response_type = XCB_CLIENT_MESSAGE;
      event.format = 32;
      event.window = target;
      event.type = activate;
      event.data.data32[0] = 2; // explicit user action in a launcher
      event.data.data32[1] = XCB_CURRENT_TIME;
      xcb_send_event(c, 0, root,
                     XCB_EVENT_MASK_SUBSTRUCTURE_REDIRECT |
                         XCB_EVENT_MASK_SUBSTRUCTURE_NOTIFY,
                     reinterpret_cast<const char *>(&event));
      return xcb_flush(c) > 0;
    }
  }
#else
  Q_UNUSED(pids)
#endif
  return false;
}

void vocum(QObject *owner, bool beta, const QSet<int> &pids,
           const Result &done) {
  QString name = beta ? "VocumBeta" : "Vocum";
  auto bus = [=](const QString &method, const QString &arg,
                 const Reply &reply) {
    request(owner, "org.freedesktop.DBus", "/org/freedesktop/DBus",
            "org.freedesktop.DBus", method, {arg}, reply);
  };
  bus("GetNameOwner", "com.iruixos." + name, [=](const QDBusMessage &reply) {
    auto address = first(reply).toString();
    if (!address.startsWith(':')) {
      done(false);
      return;
    }
    bus("GetConnectionUnixProcessID", address, [=](const QDBusMessage &r) {
      if (!pids.contains(first(r).toInt())) {
        done(false);
        return;
      }
      request(owner, address, "/com/iruixos/" + name,
              "org.freedesktop.Application", "Activate", {QVariantMap{}},
              [=](const QDBusMessage &result) { done(success(result)); });
    });
  });
}
void linkwatch(QObject *owner, const QString &socket, const QSet<int> &pids,
               const Result &done) {
  auto client = new QLocalSocket(owner);
  auto once = std::make_shared<bool>(false);
  auto finish = [=](bool sent) {
    if (std::exchange(*once, true))
      return;
    client->deleteLater();
    done(sent);
  };
  QObject::connect(client, &QLocalSocket::connected, client, [=] {
    ucred peer{};
    socklen_t size = sizeof(peer);
    if (getsockopt(client->socketDescriptor(), SOL_SOCKET, SO_PEERCRED, &peer,
                   &size) == 0 &&
        peer.uid == getuid() && pids.contains(peer.pid) &&
        client->write("show", 4) == 4) {
      client->flush();
      client->disconnectFromServer();
      finish(true);
    } else
      finish(false);
  });
  QObject::connect(client, &QLocalSocket::errorOccurred, client,
                   [=](QLocalSocket::LocalSocketError) { finish(false); });
  QTimer::singleShot(450, client, [=] { finish(false); });
  client->connectToServer(socket);
}
} // namespace

// Qt 6.4 can leave an already visible manager behind the active
// Wayland client on a forwarded --manager or --settings request.
// Prefer a supplied activation token. Otherwise let KWin switch to
// Verity's own normal window using the same checks as for other apps.
void Shell::reactivateManager() {
  if (!plasmaWayland())
    return;
  QTimer::singleShot(60, this, [this] {
    if (!quitting && manager && manager->isVisible() &&
        !manager->isActiveWindow() && !popup &&
        (!compact || !compact->isVisible()))
      kwin(this, "Verity", {int(getpid())}, [](bool) {});
  });
}

void Shell::activateApp(const QJsonObject &event) {
  const auto app = val(event, "app"), id = val(event, "id");
  QSet<int> pids;
  for (auto item : event["pids"].toArray())
    if (item.toInt() > 1)
      pids.insert(item.toInt());
  const auto attempt = ++activationNumber;
  auto finish = [=, this](bool ok) {
    if (ok || quitting || attempt != activationNumber)
      return;
    if (!event["retry"].toBool()) {
      QTimer::singleShot(625, this, [this, attempt, id] {
        if (!quitting && attempt == activationNumber)
          send(
              {{"cmd", "launch"}, {"id", id}, {"show", true}, {"retry", true}});
      });
    } else {
      message(
          app +
          " is running. Use the window switcher or its tray icon to show it.");
    }
  };
  auto window = [=, this](bool shown) {
    if (quitting || attempt != activationNumber)
      return;
    if (qApp->platformName() == "xcb") {
      finish(x11(pids) || shown);
    } else if (plasmaWayland()) {
      kwin(this, app, pids, [=](bool ok) { finish(shown || ok); });
    } else
      finish(shown);
  };
  if (app == "LinkWatch" && !val(event, "socket").isEmpty())
    linkwatch(this, val(event, "socket"), pids, window);
  else if (app == "Vocum")
    vocum(this, event["beta"].toBool(), pids, window);
  else
    window(false);
}

void Shell::watchActivity() {
  QSet<int> pids;
  for (auto item : state["processes"].toArray())
    if (item.toInt() > 1)
      pids.insert(item.toInt());
  for (int pid : processWatches.keys())
    if (!pids.contains(pid)) {
      if (auto watch = processWatches.take(pid)) {
        watch->setEnabled(false);
        watch->deleteLater();
      }
    }
  for (int pid : pids) {
    if (processWatches.contains(pid))
      continue;
    int fd = -1;
#ifdef SYS_pidfd_open
    fd = int(syscall(SYS_pidfd_open, pid, 0));
#endif
    if (fd < 0) {
      processWatches.insert(pid, nullptr);
      if (errno == ESRCH)
        activityChanged.start();
      continue;
    }
    auto watch = new QSocketNotifier(fd, QSocketNotifier::Read, this);
    processWatches.insert(pid, watch);
    connect(watch, &QObject::destroyed, [fd] { close(fd); });
    connect(watch, &QSocketNotifier::activated, this, [this, watch] {
      watch->setEnabled(false);
      activityChanged.start();
      // Catch a supervisor restart after an in-app update without leaving
      // a high-frequency poll running while the panel is hidden.
      for (int delay : {550, 1800})
        QTimer::singleShot(delay, this, [this] {
          if (!working && !quitting)
            command("activity");
        });
    });
  }
  scheduleActivity();
}

void Shell::scheduleActivity() {
  const bool visible =
      (compact && compact->isVisible()) ||
      (manager && manager->isVisible() && !manager->isMinimized());
  // Untouched tray sessions sleep. Visible views discover external launches.
  // With no pidfd support use a slow fallback while a process is active.
  const int interval = visible                                     ? 5000
                       : processWatches.values().contains(nullptr) ? 15000
                                                                   : 0;
  if (!interval)
    activityPoll.stop();
  else if (!activityPoll.isActive() || activityPoll.interval() != interval)
    activityPoll.start(interval);
}
