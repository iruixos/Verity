#include "shell.h"
#include "notifier.h"
#include <QAbstractButton>
#include <QCloseEvent>
#include <QDBusConnection>
#include <QDBusInterface>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDateTime>
#include <QDebug>
#include <QDir>
#include <QJsonDocument>
#include <QLocalServer>
#include <QLocalSocket>
#include <QLockFile>
#include <QMessageBox>
#include <QMouseEvent>
#include <QPainter>
#include <QScopedValueRollback>
#include <QScreen>
#include <QScrollBar>
#include <QShortcut>
#include <QSocketNotifier>
#include <QStandardPaths>
#include <QStyleHints>
#include <QThread>
#include <QWindow>
#include <QWindowStateChangeEvent>
#include <cstdlib>
#include <dirent.h>
#include <fcntl.h>
#include <utility>
using namespace ui;

void Shell::summon(QWidget *w) {
  const bool existing = w == manager && w->isVisible() && !w->isActiveWindow();
  if (w->isMinimized())
    w->showNormal();
  else
    w->show();
  if (QGuiApplication::platformName() == "xcb")
    w->raise();
  if (w->windowHandle() && !windows.activate(w->windowHandle()) &&
      !w->windowFlags().testFlag(Qt::BypassWindowManagerHint)) {
    w->windowHandle()->requestActivate();
    if (existing)
      reactivateManager();
  }
}

Shell::Shell(const QString &mode) : QObject(qApp), engine(start()) {
  activityChanged.setInterval(90);
  activityChanged.setSingleShot(true);
  connect(&activityChanged, &QTimer::timeout, this, [this] {
    if (!quitting)
      command("activity");
  });
  connect(&activityPoll, &QTimer::timeout, this, [this] {
    if (!working && !quitting)
      command("activity");
  });
  changes.setSingleShot(true);
  changes.setInterval(320);
  connect(&observer, &QFileSystemWatcher::fileChanged, this,
          [this] { changes.start(); });
  connect(&observer, &QFileSystemWatcher::directoryChanged, this,
          [this] { changes.start(); });
  connect(&changes, &QTimer::timeout, this, [this] {
    if (!quitting)
      command("sync");
  });
  initialDark = qApp->palette().color(QPalette::Window).lightness() < 128;
  paintTheme();
#if QT_VERSION >= QT_VERSION_CHECK(6, 5, 0)
  connect(qApp->styleHints(), &QStyleHints::colorSchemeChanged, this,
          [this](Qt::ColorScheme scheme) {
            initialDark = scheme == Qt::ColorScheme::Dark;
            paintTheme();
            refreshViews();
          });
#endif
  auto notifier =
      new QSocketNotifier(engine->descriptor(), QSocketNotifier::Read, this);
  connect(notifier, &QSocketNotifier::activated, this, [this, notifier] {
    for (;;) {
      const auto data = engine->receive();
      if (data.empty())
        break;
      const auto object =
          QJsonDocument::fromJson(QByteArray(data.data(), int(data.size())))
              .object();
      if (val(object, "kind") == "stopped") {
        notifier->setEnabled(false);
        qApp->quit();
        return;
      }
      handle(object);
    }
  });
  dismissTimer.setSingleShot(true);
  connect(&dismissTimer, &QTimer::timeout, this, [this] {
    if (compact && !compact->isActiveWindow() && !popup &&
        !QApplication::activePopupWidget() &&
        QSystemTrayIcon::isSystemTrayAvailable()) {
      compact->hide();
      dismissedAt = QDateTime::currentMSecsSinceEpoch();
    }
  });
  savedTimer.setSingleShot(true);
  connect(&savedTimer, &QTimer::timeout, this, [this] {
    savedText.clear();
    if (settingsHint)
      settingsHint->setCurrentIndex(0);
  });
  noticeTimer.setSingleShot(true);
  connect(&noticeTimer, &QTimer::timeout, this, [this] {
    notice.clear();
    refreshViews();
  });
  // A monitor, panel or scale change can reduce the usable desktop.
  auto observe = [this](QScreen *screen) {
    connect(screen, &QScreen::availableGeometryChanged, this, [this] {
      if (manager)
        fitManager(false);
      if (compact && compact->isVisible())
        refresh(compact, true);
    });
  };
  for (auto screen : qApp->screens())
    observe(screen);
  connect(qApp, &QGuiApplication::screenAdded, this, observe);
  makeTray();
  auto service = QDBusConnection::sessionBus();
  service.connect("org.freedesktop.Notifications",
                  "/org/freedesktop/Notifications",
                  "org.freedesktop.Notifications", "ActionInvoked", this,
                  SLOT(notificationAction(uint, QString)));
  QDBusConnection::systemBus().connect(
      "org.freedesktop.login1", "/org/freedesktop/login1",
      "org.freedesktop.login1.Manager", "PrepareForSleep", this,
      SLOT(sleepChanged(bool)));
  // Give the AppImage's Qt 6.4 the same desktop preference support as
  // current native builds. No startup waits or periodic D-Bus queries.
  // On Qt 6.4 signal delivery by name requires explicit registration.
  qRegisterMetaType<QDBusVariant>();
  if (!service.connect(
          "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
          "org.freedesktop.portal.Settings", "SettingChanged", this,
          SLOT(desktopChoice(QString, QString, QDBusVariant))))
    qWarning() << "Desktop preference signals unavailable"
               << service.lastError();
  readAppearance("color-scheme");
  readAppearance("reduced-motion");
  activate(mode);
  QTimer::singleShot(0, this, [this] { engine->window_ready(); });
}
Shell::~Shell() {
  notifier.reset();
  if (compact)
    windows.release(compact);
  tray.hide();
  tray.setContextMenu(nullptr);
  delete popup.data();
  delete compact.data();
  delete manager.data();
}
void Shell::readAppearance(const QString &key, bool legacy) {
  auto request = QDBusMessage::createMethodCall(
      "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
      "org.freedesktop.portal.Settings", legacy ? "Read" : "ReadOne");
  request.setAutoStartService(false);
  request << QString("org.freedesktop.appearance") << key;
  auto watch = new QDBusPendingCallWatcher(
      QDBusConnection::sessionBus().asyncCall(request, 1500), this);
  connect(watch, &QDBusPendingCallWatcher::finished, this,
          [this, key, legacy](QDBusPendingCallWatcher *w) {
            QDBusPendingReply<QDBusVariant> reply = *w;
            w->deleteLater();
            if (!reply.isError())
              desktopChoice("org.freedesktop.appearance", key, reply.value());
            else if (!legacy &&
                     reply.error().type() == QDBusError::UnknownMethod)
              readAppearance(key, true);
          });
}
void Shell::desktopChoice(const QString &group, const QString &key,
                          const QDBusVariant &setting) {
  if (group != "org.freedesktop.appearance")
    return;
  auto value = setting.variant();
  // The original portal Read() reply contains a nested variant.
  if (value.metaType() == QMetaType::fromType<QDBusVariant>())
    value = value.value<QDBusVariant>().variant();
  if (value.metaType().id() != QMetaType::UInt)
    return;
  const auto choice = value.toUInt();
  if (key == "color-scheme") {
    auto previous = isDark();
    portalScheme = choice <= 2 ? choice : 0;
    paintTheme();
    if (previous != isDark())
      refreshViews();
  } else if (key == "reduced-motion" && portalReducedMotion != (choice == 1)) {
    portalReducedMotion = choice == 1;
    if (page == "About" || page == "Settings")
      refreshViews();
  }
}
void Shell::paintTheme() {
  const int level = state["settings"].toObject()["manager_scale"].toInt(100);
  if (zoom != level) {
    // The state handler rebuilds the manager immediately after applying
    // the scale. Don't queue a second rebuild from this intermediate resize.
    QScopedValueRollback<bool> sizing(rendering, true);
    zoom = level;
    fitManager(true);
  }
  const auto settings = state["settings"].toObject();
  const auto theme = val(settings, "theme", "System");
  const bool systemDark = portalScheme ? portalScheme == 1 : initialDark;
  const bool spectrum = theme == "Spectrum";
  const bool dark =
      spectrum || theme == "Dark" || (theme == "System" && systemDark);
  const bool previous = isSpectrum();
  appearance(dark,
             spectrum ? val(settings, "spectrum_accent", "Purple") : QString());
  if (previous != isSpectrum()) {
    qApp->setWindowIcon(trayIcon(Badge::Normal));
    windows.refreshIcons();
    tray.setIcon(trayIcon(trayBadge));
  }
}
void Shell::activate(QString mode) {
  if (mode == "background")
    return;
  if (popup) {
    summon(popup);
    return;
  }
  if (mode == "manager" || mode == "settings") {
    navigate(mode == "settings" ? "Settings" : "Applications");
    return;
  }
  showPanel();
}
namespace {
struct PauseOption {
  const char *name;
  const char *code;
};
constexpr PauseOption pauses[] = {{"6 hours", "6h"},
                                  {"12 hours", "12h"},
                                  {"1 day", "day"},
                                  {"1 week", "week"},
                                  {"2 weeks", "fortnight"},
                                  {"1 month", "month"},
                                  {"Indefinitely", "indefinite"}};
} // namespace
QString Shell::when(qint64 timestamp) const {
  return localTimestamp(timestamp,
                        val(state["settings"].toObject(), "time_format"));
}
QString Shell::distance(qint64 timestamp) const {
  return timestamp ? "Checked " + when(timestamp) : "Not checked yet";
}
QString Shell::pauseLabel(qint64 until) const {
  if (until == 1)
    return "Paused until resumed";
  if (until > QDateTime::currentSecsSinceEpoch())
    return "Paused until " + when(until);
  return {};
}
QWidget *Shell::pauseControl(const QString &app) {
  auto target = app.isEmpty() ? QString("all apps") : app;
  qint64 until = app.isEmpty() ? state.value("pauseAll").toInteger()
                               : state.value("links")
                                     .toObject()
                                     .value(app)
                                     .toObject()
                                     .value("pause_until")
                                     .toInteger();
  auto active = !pauseLabel(until).isEmpty();
  auto control =
      button(active ? "Resume" : "Pause…", "clock", "quiet",
             (active ? "Resume checks for " : "Pause checks for ") + target,
             [this, app, active] {
               if (active)
                 setting("pause", "resume", app);
             });
  stamp(control, "pause-" + target);
  if (!active) {
    auto menu = new QMenu(control);
    menu->setAccessibleName("Pause checks for " + target);
    for (auto option : pauses)
      menu->addAction(option.name, this, [this, app, option] {
        setting("pause", option.code, app);
      });
    control->setMenu(menu);
  }
  return control;
}
void Shell::makeTray() {
  tray.setIcon(trayIcon(trayBadge));
  tray.setToolTip("Verity · Starting");
  menu.addAction("Open Verity", this, [this] { navigate("Applications"); });
  panelAction =
      menu.addAction("Open compact panel", this, [this] { showPanel(); });
  menu.addSeparator();
  checkAction =
      menu.addAction("Check for updates", this, [this] { command("check"); });
  batchAction = menu.addAction("Update all (0)", this,
                               [this] { command("review", "all"); });
  menu.addSeparator();
  pauseMenu = menu.addMenu("Pause all checks");
  for (auto option : pauses)
    pauseMenu->addAction(option.name, this,
                         [this, option] { setting("pause", option.code); });
  resumeAction = menu.addAction("Resume checks", this,
                                [this] { setting("pause", "resume"); });
  resumeAction->setVisible(false);
  menu.addAction("History", this, [this] { navigate("History"); });
  menu.addAction("Settings", this, [this] { navigate("Settings"); });
  menu.addSeparator();
  menu.addAction("Quit Verity", this, [this] { requestQuit(); });
  // Publish only after applying the initial disabled and hidden states.
  updateTray();
  if (windows.layerAvailable()) {
    notifier =
        std::make_unique<Notifier>(windows, tray, menu, [this](bool middle) {
          if (middle)
            navigate("Applications");
          else
            toggle(true);
        });
    if (notifier->start())
      return;
    notifier.reset();
  }
  tray.setContextMenu(&menu);
  connect(&tray, &QSystemTrayIcon::activated, this,
          [this](QSystemTrayIcon::ActivationReason reason) {
            if (reason == QSystemTrayIcon::Trigger)
              toggle(true);
            else if (reason == QSystemTrayIcon::DoubleClick && compact &&
                     compact->isVisible())
              toggle(true);
            else if (reason == QSystemTrayIcon::MiddleClick)
              navigate("Applications");
          });
  connect(&tray, &QSystemTrayIcon::messageClicked, this,
          [this] { navigate("Applications"); });
  tray.show();
}

void Shell::updateTray() {
  int pending = state.value("pending").toInt(),
      eligible = state.value("eligible").toInt();
  bool busy = working || state.value("checking").toBool() ||
              state.value("rateLimited").toBool() || state.isEmpty() ||
              quitting;
  checkAction->setEnabled(!busy);
  bool paused = state.value("paused").toBool();
  resumeAction->setVisible(paused);
  resumeAction->setEnabled(!busy);
  pauseMenu->menuAction()->setVisible(!paused);
  pauseMenu->setEnabled(!busy);
  batchAction->setEnabled(!busy && eligible > 0);
  batchAction->setVisible(eligible > 0);
  batchAction->setText(QString("Update all (%1)").arg(eligible));
  QStringList reasons;
  if (pending > eligible)
    reasons << QString("%1 %2 review")
                   .arg(pending - eligible)
                   .arg(pending - eligible == 1 ? "needs" : "need");
  if (state["unreadFailures"].toInt())
    reasons << "Failed actions in History";
  if (!warningText().isEmpty())
    reasons << "Review the warning in Verity";
  if (!state["syncErrors"].toArray().isEmpty())
    reasons << "Review linked settings";
  for (auto group : state["copyGroups"].toArray())
    if (group.toObject()["missing"].toBool())
      reasons << val(group.toObject(), "app") + " tracked copy missing";
  for (auto item : state["rows"].toArray())
    if (item.toObject()["reviewVersion"].toBool())
      reasons << "Review " + val(item.toObject(), "app") + " version";
  const auto next = !reasons.isEmpty() ? Badge::Attention
                    : pending          ? Badge::Updates
                                       : Badge::Normal;
  auto tip = QString("Verity · %1 update%2 · %3 ready\n%4")
                 .arg(pending)
                 .arg(pending == 1 ? "" : "s")
                 .arg(eligible)
                 .arg(val(state, "status", "Starting…"));
  if (!reasons.isEmpty()) {
    reasons.removeDuplicates();
    tip += "\n" + reasons.join(" · ");
  }
  if (tip != tray.toolTip())
    tray.setToolTip(tip);
  if (trayBadge != next) {
    trayBadge = next;
    tray.setIcon(trayIcon(next));
  }
  if (notifier)
    notifier->update();
}
void Shell::notify(const QString &text) {
  auto fallback = [this, text] {
    if (QSystemTrayIcon::supportsMessages())
      tray.showMessage("Verity · Updates available", text, qApp->windowIcon());
  };
  auto bus = QDBusConnection::sessionBus();
  // A disconnected bus can return an already finished call without a signal.
  if (!bus.isConnected()) {
    fallback();
    return;
  }
  auto msg = QDBusMessage::createMethodCall(
      "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
      "org.freedesktop.Notifications", "Notify");
  msg << QString("Verity") << uint(0) << QString()
      << QString("Updates available") << text.toHtmlEscaped()
      << QStringList{"default", "Open Verity"} << notificationHints() << 8000;
  auto watch = new QDBusPendingCallWatcher(bus.asyncCall(msg, 2500), this);
  connect(watch, &QDBusPendingCallWatcher::finished, this,
          [this, fallback](QDBusPendingCallWatcher *w) {
            QDBusPendingReply<uint> result = *w;
            if (!result.isError())
              lastNotification = result.value();
            else
              fallback();
            w->deleteLater();
          });
}
void Shell::notificationAction(uint id, const QString &action) {
  if (id == lastNotification && action == "default")
    navigate("Applications");
}
// Watch the atomic profile directory and exact installed files. No heartbeat,
// scan of home-directory events or extra background process.
void Shell::watchUpdates() {
  auto dir = val(state, "syncDir");
  if (!dir.isEmpty() && !observer.directories().contains(dir))
    observer.addPath(dir);
  QStringList targets;
  if (auto login = val(state, "loginFile"); !login.isEmpty())
    targets.append(login);
  for (auto value : state.value("rows").toArray()) {
    auto r = value.toObject();
    if ((r["watch"].toBool() || r["selfMonitor"].toBool()) &&
        targets.size() < 128)
      targets.append(val(r, "location"));
  }
  for (const auto &path : observer.files())
    if (!targets.contains(path))
      observer.removePath(path);
  for (const auto &path : targets)
    if (!observer.files().contains(path))
      observer.addPath(path);
}
void Shell::sleepChanged(bool asleep) {
  if (!asleep && !working)
    command("resume");
}

bool Shell::send(const QJsonObject &obj) {
  const auto data = QJsonDocument(obj).toJson(QJsonDocument::Compact);
  if (!engine->dispatch(rust::Str(data.constData(), size_t(data.size())))) {
    message("That action could not be queued. Try again.", true);
    return false;
  }
  return true;
}
void Shell::command(QString key, QString id) {
  if (working && (key == "check" || key == "review" || key == "rescan")) {
    if (popup)
      summon(popup);
    return;
  }
  QJsonObject request{{"cmd", key}};
  if (!id.isEmpty())
    request["id"] = id;
  send(request);
}
void Shell::setting(QString key, QJsonValue value, QString app) {
  QJsonObject request{{"cmd", "setting"}, {"key", key}, {"value", value}};
  if (!app.isEmpty())
    request["app"] = app;
  send(request);
}
void Shell::message(const QString &text, bool error) {
  notice = text;
  noticeError = error;
  noticeTimer.start(error ? 12000 : 4200);
  refreshViews();
}
void Shell::handle(const QJsonObject &obj) {
  auto kind = val(obj, "kind");
  if (kind == "state") {
    if (state == obj) {
      watchUpdates();
      return;
    }
    // Snapshot the previous viewport before a scale change can shrink
    // the manager and push the focused control outside the visible area.
    if (manager && manager->isVisible())
      savePosition(manager, false);
    if (state.value("loginNotice") != obj.value("loginNotice") ||
        state.value("loginReview") != obj.value("loginReview"))
      dismissedLogin.clear();
    state = obj;
    const auto newest = state["historySequence"].toInteger();
    const auto oldest = newest - state["history"].toArray().size();
    expandedHistory.removeIf(
        [=](qint64 id) { return id <= oldest || id > newest; });
    watchActivity();
    watchUpdates();
    paintTheme();
    updateTray();
    refreshViews();
  } else if (kind == "activateApp") {
    activateApp(obj);
  } else if (kind == "message") {
    if (obj["saved"].toBool() && !obj["error"].toBool() && page == "Settings" &&
        manager && manager->isVisible() && settingsHint) {
      // A successful save changes just the subtitle. Don't rebuild the
      // form again or steal vertical space from the scrolled controls.
      savedText = val(obj, "text");
      auto message = static_cast<QLabel *>(settingsHint->widget(1));
      message->setText(savedText);
      settingsHint->setCurrentIndex(1);
      savedTimer.start(4200);
    } else {
      message(val(obj, "text"), obj["error"].toBool());
    }
  } else if (kind == "removal")
    reviewRemoval(obj);
  else if (kind == "uninstall" || kind == "restore")
    reviewFiles(obj);
  else if (kind == "backups")
    showBackups(obj);
  else if (kind == "review")
    review(obj);
  else if (kind == "progress")
    showProgress(obj);
  else if (kind == "complete")
    complete(obj);
  else if (kind == "notification")
    notify(val(obj, "text"));
}

QWidget *Shell::parentWindow() const {
  if (compact && compact->isVisible())
    return compact;
  if (manager && manager->isVisible())
    return manager;
  return nullptr;
}
void Shell::showPanel(bool activated) {
  if (compact && compact->isVisible()) {
    presentPanel();
    return;
  }
  windows.locateTray(activated, [this] { presentPanel(); });
}
void Shell::presentPanel() {
  if (quitting)
    return;
  if (popup) {
    summon(popup);
    return;
  }
  if (!compact) {
    panelPosition.reset();
    compact = frame("popoverWindow");
    compact->setWindowFlags(Qt::Window | Qt::FramelessWindowHint);
    compact->setAttribute(Qt::WA_TranslucentBackground);
    compact->setWindowTitle("Verity");
    compact->setAccessibleName("Verity quick panel");
    compact->installEventFilter(this);
    column(compact);
    new QShortcut(QKeySequence(Qt::Key_Escape), compact, [this] {
      if (!popup)
        compact->hide();
    });
    new QShortcut(QKeySequence::Refresh, compact, [this] { command("check"); });
  }
  dismissTimer.stop();
  refresh(compact, true);
  windows.prepare(compact);
  summon(compact);
}

void Shell::positionPanel() {
  if (compact)
    windows.position(compact, tray.geometry());
}
void Shell::toggle(bool fromTray) {
  if (popup) {
    summon(popup);
    return;
  }
  if (compact && compact->isVisible()) {
    dismissTimer.stop();
    compact->hide();
    return;
  }
  if (fromTray && QDateTime::currentMSecsSinceEpoch() - dismissedAt < 180)
    return;
  showPanel(fromTray);
}
namespace {
bool reducedNavigation(int width) {
  return width < px(795 + qRound(520 * (textScale() - 1)));
}
bool compactControls(int width) {
  return width < px(qRound(540 * textScale()));
}
} // namespace

void Shell::fitManager(bool initial) {
  if (!manager || manager->isMaximized() || manager->isFullScreen())
    return;
  auto screen = manager->screen();
  if (!screen)
    return;
  // Reserve room for decorations without forcing compositor placement.
  const auto room = (screen->availableGeometry().size() - QSize(16, 50))
                        .expandedTo(QSize(320, 300));
  const auto minimum = QSize(px(540), px(385)).boundedTo(room);
  manager->setMinimumSize(minimum);
  // Leave enough room for full navigation and the five-row inventory.
  const QSize full(px(948 + qRound(620 * (textScale() - 1))),
                   px(676 + qRound(320 * (textScale() - 1))));
  const auto preferred = initial ? full : manager->size();
  manager->resize(preferred.boundedTo(room));
  if (initial)
    openingSize(manager, minimum);
}

void Shell::navigate(QString target) {
  windows.cancelLookup();
  if (quitting)
    return;
  if (popup) {
    summon(popup);
    return;
  }
  if (compact)
    compact->hide();
  if (!manager) {
    manager = frame("window");
    manager->setWindowTitle("Verity");
    manager->setAccessibleName("Verity application manager");
    manager->installEventFilter(this);
    column(manager);
    new QShortcut(QKeySequence::Refresh, manager, [this] { command("check"); });
    new QShortcut(QKeySequence::Quit, manager, [this] { requestQuit(); });
    new QShortcut(QKeySequence("Ctrl+,"), manager,
                  [this] { navigate("Settings"); });
    new QShortcut(QKeySequence("Ctrl+W"), manager,
                  [this] { manager->close(); });
  }
  if (!manager->isVisible())
    fitManager(true);
  bool switching = page != target;
  if (switching || !manager->isVisible())
    manager->setProperty("focusNavigation", true);
  manager->setProperty("expandSections", switching && target == "Settings");
  page = target;
  slim = reducedNavigation(manager->width());
  small = compactControls(manager->width());
  if (switching)
    manager->setProperty("resetScroll", true);
  refresh(manager, false);
  summon(manager);
}
bool Shell::eventFilter(QObject *o, QEvent *e) {
  if ((o == compact || o == manager) &&
      (e->type() == QEvent::Hide || e->type() == QEvent::Show ||
       e->type() == QEvent::WindowStateChange)) {
    if (e->type() != QEvent::Hide)
      activityChanged.start();
    QTimer::singleShot(0, this, &Shell::scheduleActivity);
  }
  if (o == compact) {
    // Hiding a Qt Wayland window can destroy its wl_surface. Never reuse a
    // role or an output binding across activations.
    if (e->type() == QEvent::Hide && windows.release(compact)) {
      compact->deleteLater();
      compact = nullptr;
      return false;
    }
    if (e->type() == QEvent::WindowDeactivate && !popup && !quitting)
      dismissTimer.start(115);
    if (e->type() == QEvent::WindowActivate)
      dismissTimer.stop();
    if (e->type() == QEvent::MouseButtonPress) {
      auto m = static_cast<QMouseEvent *>(e);
      if (m->position().y() < 60 && m->button() == Qt::LeftButton &&
          compact->windowHandle())
        compact->windowHandle()->startSystemMove();
    }
    if (e->type() == QEvent::Close && !quitting) {
      compact->hide();
      static_cast<QCloseEvent *>(e)->ignore();
      return true;
    }
  }
  if (o == manager) {
    if (e->type() == QEvent::Close && !quitting) {
      static_cast<QCloseEvent *>(e)->ignore();
      if (state.value("settings")
              .toObject()
              .value("close_to_tray")
              .toBool(true))
        manager->hide();
      else
        requestQuit();
      return true;
    }
    if (e->type() == QEvent::ScreenChangeInternal)
      QTimer::singleShot(0, this, [this] { fitManager(false); });
    if (e->type() == QEvent::Resize && !rendering &&
        (slim != reducedNavigation(manager->width()) ||
         small != compactControls(manager->width()) ||
         (page == "Settings" && manager->property("compactSections").toBool() !=
                                    (slim || manager->height() < px(490))))) {
      slim = reducedNavigation(manager->width());
      small = compactControls(manager->width());
      QTimer::singleShot(0, this, [this] {
        if (manager)
          refresh(manager, false);
      });
    }
  }
  return QObject::eventFilter(o, e);
}

void Shell::savePosition(QWidget *target, bool panel) {
  // Several worker events may arrive in one Qt event-loop turn. Keep
  // the original position until the newest layout has actually settled.
  auto &pending = panel ? panelPosition : managerPosition;
  const bool reset = target->property("resetScroll").toBool();
  if (!pending || reset) {
    pending.emplace();
    auto old = target->findChild<QScrollArea *>();
    auto focus = target->focusWidget();
    if (old && !reset)
      pending->value = old->verticalScrollBar()->value();
    if (focus && !reset && focus->window() == target) {
      pending->key = focus->property("key").toString();
      if (old && old->widget()->isAncestorOf(focus)) {
        const auto y = focus->mapTo(old->viewport(), QPoint()).y();
        if (y >= 0 && y + focus->height() <= old->viewport()->height())
          pending->offset = y;
        else
          pending->key.clear();
      }
    }
  }
  if (!panel && target->property("focusNavigation").toBool()) {
    pending->key = "nav-" + page;
    pending->offset = -1;
    target->setProperty("focusNavigation", false);
  }
  target->setProperty("resetScroll", false);
}

void Shell::refresh(QWidget *target, bool panel) {
  if (!target || rendering)
    return;
  // A refresh replaces the widget tree. Keep a pressed control alive through
  // release, including Qt's delayed AT-SPI press. One pending retry per button
  // is enough. If the click navigates away, deleting the button cancels it.
  if (target->isVisible()) {
    for (auto button : target->findChildren<QAbstractButton *>()) {
      if (!button->isDown() || !button->isVisible() ||
          button->window() != target)
        continue;
      if (!button->property("refreshPending").toBool()) {
        button->setProperty("refreshPending", true);
        QTimer::singleShot(125, button, [this, button, target, panel] {
          button->setProperty("refreshPending", false);
          if (button->isVisible() && button->window() == target)
            refresh(target, panel);
        });
      }
      return;
    }
  }
  QScopedValueRollback<bool> drawing(rendering, true);
  QScopedValueRollback<int> level(
      zoom,
      panel ? state["settings"].toObject()["tray_scale"].toInt(100) : zoom);
  savePosition(target, panel);
  styleWindow(target);
  auto screen = target->screen();
  if (panel) {
    if (auto trayScreen = windows.screen(tray.geometry()))
      screen = trayScreen;
  }
  if (!screen)
    return;
  const auto area = panel ? windows.available(screen, tray.geometry())
                          : screen->availableGeometry();
  const int limit = area.height() - (panel ? 18 : 50);
  if (panel) {
    const int width = px(qMax(qRound(382 * textScale()),
                              310 + 4 * QFontMetrics(qApp->font()).height()));
    target->setFixedSize(qMin(width, area.width() - 10), qMin(px(474), limit));
  } else {
    slim = reducedNavigation(target->width());
    small = compactControls(target->width());
  }
  QWidget *body = panel ? panelView() : managerView();
  replace(target, body);
  // Let Qt resolve nested layout widths and wrapped rows before first
  // paint. Only bounded content should cause the manager to grow.
  const bool fit = panel || ((page == "About" || page == "Applications") &&
                             !target->isMaximized() && !target->isFullScreen());
  if (fit) {
    target->ensurePolished();
    target->layout()->activate();
    body->layout()->activate();
    fitContents(target, limit, panel ? Fit::Panel : Fit::Grow);
  }
  if (panel)
    positionPanel();
  QTimer::singleShot(0, body, [this, body, target, panel, limit, fit] {
    if (body->parentWidget() != target)
      return;
    if (fit) {
      QScopedValueRollback<int> level(
          zoom,
          panel ? state["settings"].toObject()["tray_scale"].toInt(100) : zoom);
      fitContents(target, limit, panel ? Fit::Panel : Fit::Grow);
      if (panel)
        positionPanel();
    }
    auto pos =
        std::exchange(panel ? panelPosition : managerPosition, std::nullopt);
    if (!pos)
      return;
    auto sc = body->findChild<QScrollArea *>();
    if (!pos->key.isEmpty())
      for (auto widget : body->findChildren<QWidget *>()) {
        if (widget->property("key") == pos->key && widget->isEnabled() &&
            widget->isVisibleTo(body)) {
          widget->setFocus(Qt::OtherFocusReason);
          if (sc && sc->widget()->isAncestorOf(widget) && pos->offset >= 0) {
            // Preserve the active control's viewport coordinate even
            // when scaling or text wrapping changed the preceding rows.
            const int offset =
                qMin(pos->offset,
                     qMax(0, sc->viewport()->height() - widget->height()));
            pos->value = widget->mapTo(sc->widget(), QPoint()).y() - offset;
          }
          break;
        }
      }
    if (sc)
      sc->verticalScrollBar()->setValue(pos->value);
  });
}
void Shell::refreshViews() {
  if (manager && manager->isVisible())
    refresh(manager, false);
  if (compact && compact->isVisible())
    refresh(compact, true);
}
void Shell::requestQuit() {
  windows.cancelLookup();
  if (quitting)
    return;
  auto stop = [this] {
    quitting = true;
    command("quit");
    updateTray();
    if (working && stage)
      stage->setText("Stopping safely…");
    else {
      if (compact)
        compact->hide();
      if (manager)
        manager->hide();
    }
  };
  if (working && popup) {
    if (stopPrompt) {
      summon(stopPrompt);
      return;
    }
    summon(popup);
    auto prompt =
        new QMessageBox(QMessageBox::Question, "Quit Verity?",
                        "Verity will cancel pending downloads and finish any "
                        "file change already in progress before quitting.",
                        QMessageBox::Cancel, popup);
    stopPrompt = prompt;
    prompt->setAttribute(Qt::WA_DeleteOnClose);
    prompt->setWindowModality(Qt::ApplicationModal);
    auto quit = prompt->addButton("Quit safely", QMessageBox::DestructiveRole);
    prompt->setDefaultButton(QMessageBox::Cancel);
    connect(prompt, &QMessageBox::finished, this, [this, prompt, quit, stop] {
      stopPrompt = nullptr;
      if (working && prompt->clickedButton() == quit)
        stop();
    });
    prompt->show();
    return;
  }
  if (popup) {
    summon(popup);
    return;
  }
  if (!parentWindow())
    showPanel();
  ask("Quit Verity?",
      "Monitoring and update notifications will stop until you start Verity "
      "again.",
      "Quit", stop);
}

static int mainLoop(const QString &mode) {
  QString runtime =
      QStandardPaths::writableLocation(QStandardPaths::RuntimeLocation);
  if (runtime.isEmpty()) {
    qCritical() << "No private runtime directory";
    return 1;
  }
  const auto path = runtime + "/org.iruixos.verity";
  QLockFile lock(path + ".lock");
  lock.setStaleLockTime(0);
  if (!lock.tryLock()) {
    for (int i = 0; i < 12; i++) {
      QLocalSocket client;
      client.connectToServer(path);
      if (client.waitForConnected(80)) {
        client.write(mode.toUtf8() + "\n");
        client.flush();
        if (client.bytesToWrite() > 0)
          client.waitForBytesWritten(250);
        client.disconnectFromServer();
        return 0;
      }
      QThread::msleep(40);
    }
    qCritical() << "Verity is already running but cannot be reached";
    return 1;
  }
  QLocalServer server;
  server.setSocketOptions(QLocalServer::UserAccessOption);
  QLocalServer::removeServer(path);
  if (!server.listen(path)) {
    qCritical() << "Cannot listen in the runtime directory";
    return 1;
  }
  Shell shell(mode);
#ifdef VERITY_UI_TESTS
  extern void runDriver(Shell *);
  if (qEnvironmentVariableIsSet("VERITY_UI_CAPTURE"))
    QTimer::singleShot(0, &shell, [&shell] { runDriver(&shell); });
#endif
  QObject::connect(&server, &QLocalServer::newConnection, &shell, [&] {
    while (server.hasPendingConnections()) {
      auto socket = server.nextPendingConnection();
      socket->setReadBufferSize(48);
      auto read = [&shell, socket] {
        if (!socket->canReadLine())
          return;
        auto action = QString::fromUtf8(socket->readLine(40)).trimmed();
        if (QStringList{"manager", "compact", "settings"}.contains(action))
          shell.activate(action);
        socket->disconnectFromServer();
      };
      QObject::connect(socket, &QLocalSocket::readyRead, socket, read);
      QObject::connect(socket, &QLocalSocket::disconnected, socket,
                       &QObject::deleteLater);
      QTimer::singleShot(1000, socket, &QObject::deleteLater);
      read();
    }
  });
  return qApp->exec();
}

// The AppImage runtime holds a descriptor for its FUSE mount and a pipe
// until this desktop exits. Keep them in this process only. Inheriting either
// in the restart helper (or a launched application) can pin the old mount.
// Do this before Qt starts any threads. No assumptions about descriptor
// numbers.
static void isolateRuntimeDescriptors() {
  if (!qEnvironmentVariableIsSet("APPDIR") ||
      !qEnvironmentVariableIsSet("APPIMAGE"))
    return;
  DIR *dir = opendir("/proc/self/fd");
  if (!dir)
    return;
  while (const auto *entry = readdir(dir)) {
    char *end = nullptr;
    const auto fd = std::strtol(entry->d_name, &end, 10);
    if (*end != '\0' || fd < 3 || fd == dirfd(dir))
      continue;
    const int flags = fcntl(int(fd), F_GETFD);
    if (flags >= 0 && !(flags & FD_CLOEXEC))
      fcntl(int(fd), F_SETFD, flags | FD_CLOEXEC);
  }
  closedir(dir);
}

int32_t desktop(rust::Str mode) {
  isolateRuntimeDescriptors();
  int argc = 1;
  char name[] = "verity";
  char *argv[] = {name, nullptr};
  // A layer surface must not also receive an xdg_toplevel role. This
  // flag only applies to the opt-in compact window on supported desktops.
  qputenv("QT_WAYLAND_USE_BYPASSWINDOWMANAGERHINT", "1");
  QApplication app(argc, argv);
  app.setApplicationName("Verity");
  app.setOrganizationName("iruixos");
  app.setDesktopFileName("org.iruixos.verity");
  app.setWindowIcon(ui::trayIcon(ui::Badge::Normal));
  app.setQuitOnLastWindowClosed(false);
  app.setStyle("Fusion");
#ifdef VERITY_UI_TESTS
  if (qEnvironmentVariableIsSet("VERITY_UI_CAPTURE") &&
      qEnvironmentVariableIsSet("VERITY_TEST_FONT_PX")) {
    auto font = app.font();
    font.setPixelSize(
        qBound(14, qEnvironmentVariableIntValue("VERITY_TEST_FONT_PX"), 22));
    app.setFont(font);
  }
#endif
  try {
    return mainLoop(QString::fromUtf8(mode.data(), qsizetype(mode.size())));
  } catch (const std::exception &e) {
    qCritical() << "Verity startup failed" << e.what();
    return 1;
  }
}
