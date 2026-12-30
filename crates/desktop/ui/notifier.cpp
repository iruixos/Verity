#include "notifier.h"
#include "anchor.h"
#include <QApplication>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusMetaType>
#include <QDBusPendingCall>
#include <QDBusServiceWatcher>
#include <QMenu>
#include <QSystemTrayIcon>
#include <QTimer>
#include <QtEndian>

namespace {
const auto watcher = QStringLiteral("org.kde.StatusNotifierWatcher");
const auto path = QStringLiteral("/StatusNotifierItem");

template <class... Values>
QDBusArgument &write(QDBusArgument &out, const Values &...fields) {
  out.beginStructure();
  (out << ... << fields);
  out.endStructure();
  return out;
}
template <class... Values>
const QDBusArgument &read(const QDBusArgument &in, Values &...fields) {
  in.beginStructure();
  (in >> ... >> fields);
  in.endStructure();
  return in;
}
} // namespace
QDBusArgument &operator<<(QDBusArgument &a, const TrayImage &v) {
  return write(a, v.width, v.height, v.bytes);
}
const QDBusArgument &operator>>(const QDBusArgument &a, TrayImage &v) {
  return read(a, v.width, v.height, v.bytes);
}
QDBusArgument &operator<<(QDBusArgument &a, const TrayTip &v) {
  return write(a, v.name, v.images, v.title, v.description);
}
const QDBusArgument &operator>>(const QDBusArgument &a, TrayTip &v) {
  return read(a, v.name, v.images, v.title, v.description);
}
QDBusArgument &operator<<(QDBusArgument &a, const MenuItem &v) {
  return write(a, v.id, v.properties);
}
const QDBusArgument &operator>>(const QDBusArgument &a, MenuItem &v) {
  return read(a, v.id, v.properties);
}
QDBusArgument &operator<<(QDBusArgument &a, const MenuLayout &v) {
  return write(a, v.item.id, v.item.properties, v.children);
}
const QDBusArgument &operator>>(const QDBusArgument &a, MenuLayout &v) {
  return read(a, v.item.id, v.item.properties, v.children);
}
QDBusArgument &operator<<(QDBusArgument &a, const MenuEvent &v) {
  return write(a, v.id, v.name, v.data, v.timestamp);
}
const QDBusArgument &operator>>(const QDBusArgument &a, MenuEvent &v) {
  return read(a, v.id, v.name, v.data, v.timestamp);
}

TrayMenu::TrayMenu(QMenu &root) {
  qDBusRegisterMetaType<MenuItem>();
  qDBusRegisterMetaType<QList<MenuItem>>();
  qDBusRegisterMetaType<MenuLayout>();
  qDBusRegisterMetaType<MenuEvent>();
  qDBusRegisterMetaType<QList<MenuEvent>>();
  actions.append(root.menuAction());
  index(&root);
}
QString TrayMenu::direction() const {
  return qApp->isRightToLeft() ? "rtl" : "ltr";
}
void TrayMenu::index(QMenu *root) {
  for (auto action : root->actions()) {
    actions.append(action);
    if (auto submenu = action->menu())
      index(submenu);
    connect(action, &QAction::changed, this, [this] {
      if (queued)
        return;
      queued = true;
      QTimer::singleShot(0, this, [this] {
        queued = false;
        emit LayoutUpdated(++revision, 0);
      });
    });
  }
}
MenuItem TrayMenu::item(int id, const QStringList &names) const {
  MenuItem result{id, {}};
  auto action = actions.value(id);
  if (!action)
    return result;
  auto add = [&](const QString &key, const QVariant &value) {
    if (names.isEmpty() || names.contains(key))
      result.properties.insert(key, value);
  };
  if (action->menu())
    add("children-display", "submenu");
  if (id != 0) {
    add("enabled", action->isEnabled());
    add("visible", action->isVisible());
    if (action->isSeparator())
      add("type", "separator");
    else
      add("label", action->text());
  }
  return result;
}
MenuLayout TrayMenu::tree(int id, int depth, const QStringList &names) const {
  MenuLayout result{item(id, names), {}};
  auto action = actions.value(id);
  if (action && action->menu() && depth != 0)
    for (auto child : action->menu()->actions()) {
      const int index = actions.indexOf(child);
      if (index > 0 && child->isVisible())
        result.children.append(QDBusVariant(QVariant::fromValue(
            tree(index, depth < 0 ? -1 : depth - 1, names))));
    }
  return result;
}
uint TrayMenu::GetLayout(int parent, int depth, const QStringList &names,
                         MenuLayout &layout) {
  layout = tree(parent, depth, names);
  return revision;
}
QList<MenuItem> TrayMenu::GetGroupProperties(const QList<int> &ids,
                                             const QStringList &names) {
  QList<MenuItem> result;
  for (int i = 0; i < actions.size(); ++i)
    if (ids.isEmpty() || ids.contains(i))
      result.append(item(i, names));
  return result;
}
QDBusVariant TrayMenu::GetProperty(int id, const QString &name) {
  return QDBusVariant(item(id, {name}).properties.value(name, QString()));
}
bool TrayMenu::trigger(int id, const QString &name) {
  auto action = actions.value(id);
  if (!action)
    return false;
  if (name != "clicked")
    return true;
  if (!action->isEnabled() || !action->isVisible() || action->menu() ||
      action->isSeparator())
    return false;
  if (auto parent = qobject_cast<QMenu *>(action->parent());
      parent && (!parent->isEnabled() || !parent->menuAction()->isVisible()))
    return false;
  action->trigger();
  return true;
}
void TrayMenu::Event(int id, const QString &name, const QDBusVariant &, uint) {
  trigger(id, name);
}
QList<int> TrayMenu::EventGroup(const QList<MenuEvent> &events) {
  QList<int> errors;
  for (const auto &event : events)
    if (!trigger(event.id, event.name))
      errors.append(event.id);
  return errors;
}
bool TrayMenu::AboutToShow(int) { return false; }
QList<int> TrayMenu::AboutToShowGroup(const QList<int> &ids,
                                      QList<int> &errors) {
  for (int id : ids)
    if (!actions.value(id))
      errors.append(id);
  return {};
}

Notifier::Notifier(DesktopWindows &desktop, QSystemTrayIcon &icon, QMenu &root,
                   std::function<void(bool)> callback)
    : windows(desktop), tray(icon), menu(root), open(std::move(callback)) {
  qDBusRegisterMetaType<TrayImage>();
  qDBusRegisterMetaType<QList<TrayImage>>();
  qDBusRegisterMetaType<TrayTip>();
}
bool Notifier::start() {
  auto bus = QDBusConnection::sessionBus();
  const auto exports = QDBusConnection::ExportAllSlots |
                       QDBusConnection::ExportAllSignals |
                       QDBusConnection::ExportAllProperties;
  if (!bus.registerObject(menuPath().path(), &menu, exports))
    return false;
  if (!bus.registerObject(path, this, exports)) {
    bus.unregisterObject(menuPath().path());
    return false;
  }
  registered = true;
  update(false);
  auto service = new QDBusServiceWatcher(
      watcher, bus, QDBusServiceWatcher::WatchForRegistration, this);
  connect(service, &QDBusServiceWatcher::serviceRegistered, this,
          &Notifier::registerItem);
  registerItem();
  return true;
}
void Notifier::registerItem() {
  auto message = QDBusMessage::createMethodCall(
      watcher, "/StatusNotifierWatcher", watcher, "RegisterStatusNotifierItem");
  message << path;
  message.setAutoStartService(false);
  QDBusConnection::sessionBus().asyncCall(message, 2000);
}
Notifier::~Notifier() {
  if (!registered)
    return;
  auto bus = QDBusConnection::sessionBus();
  bus.unregisterObject(path);
  bus.unregisterObject(menuPath().path());
}
TrayTip Notifier::tip() const {
  return {{}, {}, "Verity", description.toHtmlEscaped()};
}
void Notifier::update(bool needsAttention) {
  const bool newStatus = attention != needsAttention;
  const bool newTip = description != tray.toolTip();
  const bool newIcon = iconKey != tray.icon().cacheKey() || pixmaps.isEmpty();
  description = tray.toolTip();
  attention = needsAttention;
  if (newIcon) {
    iconKey = tray.icon().cacheKey();
    pixmaps.clear();
    for (int size : {16, 22, 24, 32, 48, 64}) {
      const auto image = tray.icon()
                             .pixmap(QSize(size, size), 1.0)
                             .toImage()
                             .convertToFormat(QImage::Format_ARGB32);
      if (image.isNull())
        continue;
      QByteArray bytes(image.sizeInBytes(), Qt::Uninitialized);
      qToBigEndian<quint32>(image.constBits(), image.sizeInBytes() / 4,
                            bytes.data());
      pixmaps.append({image.width(), image.height(), bytes});
    }
    emit NewIcon();
  }
  if (newStatus || (attention && newIcon))
    emit NewAttentionIcon();
  if (newStatus)
    emit NewStatus(status());
  if (newTip)
    emit NewToolTip();
}
void Notifier::Activate(int x, int y) {
  windows.trayPoint(x, y);
  open(false);
}
void Notifier::SecondaryActivate(int x, int y) {
  windows.trayPoint(x, y);
  open(true);
}
void Notifier::ContextMenu(int x, int y) { Activate(x, y); }
void Notifier::Scroll(int, const QString &) {}
void Notifier::ProvideXdgActivationToken(const QString &value) {
  windows.provideToken(value);
}
