#include "anchor.h"
#include "wlr-layer-shell-unstable-v1.h"
#include "xdg-activation-v1.h"
#include "xdg-toplevel-icon-v1.h"
#include <QApplication>
#include <QCursor>
#include <QDBusConnection>
#include <QDBusMessage>
#include <QDBusPendingCallWatcher>
#include <QDBusPendingReply>
#include <QDateTime>
#include <QEvent>
#include <QIcon>
#include <QImage>
#include <QJsonArray>
#include <QJsonDocument>
#include <QPointer>
#include <QScreen>
#include <QTimer>
#include <QWidget>
#include <QWindow>
#include <qpa/qplatformnativeinterface.h>
#include <sys/mman.h>
#include <unistd.h>

namespace {
QPlatformNativeInterface *platform() {
  return QGuiApplication::platformNativeInterface();
}
wl_surface *surface(QWindow *window) {
  return window && window->handle()
             ? static_cast<wl_surface *>(
                   platform()->nativeResourceForWindow("surface", window))
             : nullptr;
}

// Plasma passes the icon centre. Its floating panels include insets that
// KWin does not count in the exclusive zone, and the zone can lag a panel
// move. Compute the adjacent edge from the centre in logical coordinates.
// Leave all other compositors in charge of their reserved zones.
bool plasmaSession() {
  static const bool plasma = qEnvironmentVariable("XDG_CURRENT_DESKTOP")
                                 .split(':')
                                 .contains("KDE", Qt::CaseInsensitive);
  return plasma;
}
bool plasmaPanel(QScreen *output, const QRect &button) {
  return plasmaSession() && button.isValid() &&
         output->geometry().contains(button.center());
}
QRect panelArea(QScreen *screen, const QRect &button) {
  if (!plasmaPanel(screen, button))
    return screen->availableGeometry();
  const auto area = screen->geometry();
  const auto at = button.center();
  const int top = at.y() - area.top(), bottom = area.bottom() + 1 - at.y();
  const int left = at.x() - area.left(), right = area.right() + 1 - at.x();
  const int depth = qMin(qMin(left, right), qMin(top, bottom));
  // Some hosts pass a pointer inside an expanded tray. Limit the
  // displacement so the popover still has room for usable controls.
  const int inset =
      qMin(qBound(24, 2 * depth, 160), qMin(area.width(), area.height()) / 3);
  if (depth == top)
    return area.adjusted(0, inset, 0, 0);
  if (depth == bottom)
    return area.adjusted(0, 0, 0, -inset);
  if (depth == left)
    return area.adjusted(inset, 0, 0, 0);
  return area.adjusted(0, 0, -inset, 0);
}

// XEmbed may give the end slot of a horizontal tray a tall, narrow
// rectangle (and the converse for a vertical tray). Its centre is then
// closer to the wrong screen edge. Use the outside border, reserved space
// and finally the aspect ratio for a slot touching two edges.
bool horizontal(const QRect &output, const QRect &area, const QRect &button) {
  const int dx =
      qMin(button.left() - output.left(), output.right() - button.right());
  const int dy =
      qMin(button.top() - output.top(), output.bottom() - button.bottom());
  const bool side =
      button.left() < area.left() || button.right() > area.right();
  const bool end = button.top() < area.top() || button.bottom() > area.bottom();
  if (side != end)
    return end;
  if (dx == dy)
    return button.height() >= button.width();
  return dy < dx;
}

QRect xembedArea(QScreen *screen, const QRect &button) {
  auto area = screen->availableGeometry();
  const auto output = screen->geometry();
  if (!button.isValid() || !output.contains(button.center()))
    return area;
  if (horizontal(output, area, button)) {
    if (button.center().y() <= output.center().y())
      area.setTop(qMax(area.top(), button.bottom() + 1));
    else
      area.setBottom(qMin(area.bottom(), button.top() - 1));
  } else if (button.center().x() <= output.center().x()) {
    area.setLeft(qMax(area.left(), button.right() + 1));
  } else {
    area.setRight(qMin(area.right(), button.left() - 1));
  }
  return area;
}

// D-Bus activation is in global logical coordinates. Keep the adjacent
// edge clear even if the click was at the very end of a panel.
QPoint panelOrigin(const QRect &output, const QRect &area, const QRect &button,
                   const QSize &size, bool layer) {
  constexpr int gap = 5;
  const auto center = button.center();
  const int left = center.x() - output.left(),
            right = output.right() - center.x();
  const int top = center.y() - output.top(),
            bottom = output.bottom() - center.y();
  int x = center.x() - size.width() / 2, y = center.y() - size.height() / 2;
  if (layer ? qMin(top, bottom) <= qMin(left, right)
            : horizontal(output, area, button)) {
    // The layer work area already accounts for the panel.
    if (top <= bottom)
      y = (layer ? area.top() : button.bottom() + 1) + gap;
    else
      y = (layer ? area.bottom() + 1 : button.top()) - size.height() - gap;
  } else if (left <= right) {
    x = (layer ? area.left() : button.right() + 1) + gap;
  } else {
    x = (layer ? area.right() + 1 : button.left()) - size.width() - gap;
  }
  return {
      qBound(area.left() + gap, x,
             qMax(area.left() + gap, area.right() + 1 - size.width() - gap)),
      qBound(area.top() + gap, y,
             qMax(area.top() + gap, area.bottom() + 1 - size.height() - gap))};
}

// Plasma's launcher and D-Bus menus do not send Activate(x,y). Ask for
// the tray widget itself, not the mouse position in the file manager.
// The query is a compile-time constant. Never interpolate paths, arguments,
// settings, release text or values from the bus into Plasma scripting.
constexpr auto trayGeometry = R"JS((function () {
    const result = [];
    for (const p of panels()) {
        if (p.screen < 0) continue;
        const s = screenGeometry(p.screen);
        for (const tray of p.widgets("org.kde.plasma.systemtray")) {
            const g = tray.geometry;
            if (g.width > 0 && g.height > 0) {
                result.push([s.x, s.y, s.width, s.height, p.location,
                             g.x, g.y, g.width, g.height, p.lengthMode, p.alignment,
                             p.offset, p.length]);
            }
        }
    }
    print(JSON.stringify(result));
})();)JS";

// The widget is panel-local. Map its centre into global logical screen
// coordinates. A full panel spans the screen even when p.length contains
// the stored custom length. Reject replies for disconnected outputs.
QRect plasmaTray(const QString &text) {
  if (text.size() > 4096)
    return {};
  const auto panels = QJsonDocument::fromJson(text.toUtf8()).array();
  QRect candidate;
  for (const auto &panel : panels) {
    const auto v = panel.toArray();
    if (v.size() != 13)
      continue;
    const auto edge = v[4].toString();
    const bool row = edge == "top" || edge == "bottom";
    if (!row && edge != "left" && edge != "right")
      continue;
    const auto screens = QGuiApplication::screens();
    for (auto screen : screens) {
      const auto r = screen->geometry();
      if (v[0].toInt(INT_MIN) != r.x() || v[1].toInt(INT_MIN) != r.y() ||
          qAbs(v[2].toDouble(-1) - r.width()) > 1 ||
          qAbs(v[3].toDouble(-1) - r.height()) > 1)
        continue;
      const auto extent = row ? r.width() : r.height();
      const QRectF widget(v[5].toDouble(-1), v[6].toDouble(-1), v[7].toDouble(),
                          v[8].toDouble());
      if (!widget.isValid() || widget.x() < 0 || widget.y() < 0 ||
          widget.right() > r.width() + 1 || widget.bottom() > r.height() + 1)
        continue;
      const auto center = widget.center();
      int along = qRound(row ? center.x() : center.y());
      int depth = qRound(row ? center.y() : center.x());
      if (depth < 1 || extent < 2 * depth + 2 || depth > qMin(160, extent / 3))
        continue;
      const auto length = v[12].toInt();
      const auto offset = v[11].toInt();
      if (v[9].toString() != "fill" && length > 0 && length < extent &&
          offset >= 0 && offset <= extent && along < length) {
        const auto align = v[10].toString();
        if (align == "center")
          along += (extent - length) / 2 + offset;
        else if (align == (row ? "right" : "left"))
          along += extent - length - offset;
        else
          along += offset;
      }
      if (along < 0 || along >= extent)
        continue;
      along = qBound(depth + 1, along, extent - depth - 1);
      const auto at =
          r.topLeft() +
          (row ? QPoint(along, edge == "top" ? depth : r.height() - depth)
               : QPoint(edge == "left" ? depth : r.width() - depth, along));
      if (!r.contains(at))
        continue;
      candidate = QRect(at, QSize(1, 1));
      if (screen == QGuiApplication::primaryScreen())
        return candidate;
    }
  }
  return candidate;
}

// Initial discovery and the empty surface handshake must not dispatch Qt
// events inside a layout pass. Subsequent events use Qt's normal event loop.
class Handshake {
public:
  explicit Handshake(wl_display *display)
      : d(display), events(wl_display_create_queue(d)) {}
  template <typename T> T *isolate(T *value) {
    wl_proxy_set_queue(reinterpret_cast<wl_proxy *>(value), events);
    return value;
  }
  bool flush() { return wl_display_roundtrip_queue(d, events) >= 0; }
  template <typename T> static void resume(T *value) {
    if (value)
      wl_proxy_set_queue(reinterpret_cast<wl_proxy *>(value), nullptr);
  }
  ~Handshake() { wl_event_queue_destroy(events); }

private:
  wl_display *d;
  wl_event_queue *events;
};
} // namespace

struct DesktopWindows::Native {
  wl_display *display = nullptr;
  zwlr_layer_shell_v1 *shell = nullptr;
  xdg_activation_v1 *activation = nullptr;
  zwlr_layer_surface_v1 *layer = nullptr;
  QPointer<QWidget> panel;
  bool configured = false, closed = false;
  QRect last;
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
  xdg_toplevel_icon_manager_v1 *icons = nullptr;
  wl_shm *memory = nullptr;
  xdg_toplevel_icon_v1 *mark = nullptr;
  wl_buffer *pixels = nullptr;

  // Qt 6.4 doesn't transmit the application icon to a Wayland compositor.
  // Keep the SVG's immutable pixel data in anonymous memory. No app menu
  // shortcut or icon cache entry is needed just to display our title bar.
  void clearMark() {
    if (mark)
      xdg_toplevel_icon_v1_destroy(mark);
    if (pixels)
      wl_buffer_destroy(pixels);
    mark = nullptr;
    pixels = nullptr;
  }
  void windowIcon(QWindow *window) {
    if (!icons || !memory || !window->handle() ||
        window->property("verityIconSent").toBool())
      return;
    auto top = static_cast<xdg_toplevel *>(
        platform()->nativeResourceForWindow("xdg_toplevel", window));
    if (!top)
      return;
    if (!mark) {
      constexpr int edge = 128;
      const auto image =
          qApp->windowIcon()
              .pixmap(QSize(edge, edge), 1.0)
              .toImage()
              .convertToFormat(QImage::Format_ARGB32_Premultiplied);
      if (image.isNull() || image.width() != image.height())
        return;
      int fd = memfd_create("verity-icon", MFD_CLOEXEC);
      if (fd < 0)
        return;
      const auto bytes = image.sizeInBytes();
      if (::write(fd, image.constBits(), bytes) != bytes) {
        ::close(fd);
        return;
      }
      wl_shm_pool *pool = wl_shm_create_pool(memory, fd, int(bytes));
      ::close(fd);
      pixels = wl_shm_pool_create_buffer(pool, 0, image.width(), image.height(),
                                         image.bytesPerLine(),
                                         WL_SHM_FORMAT_ARGB8888);
      wl_shm_pool_destroy(pool);
      mark = xdg_toplevel_icon_manager_v1_create_icon(icons);
      xdg_toplevel_icon_v1_add_buffer(mark, pixels, 1);
    }
    xdg_toplevel_icon_manager_v1_set_icon(icons, top, mark);
    window->setProperty("verityIconSent", true);
    window->requestUpdate();
  }
#endif
  static void global(void *data, wl_registry *registry, uint32_t id,
                     const char *type, uint32_t version) {
    auto &self = *static_cast<Native *>(data);
    auto bind = [&](auto &object, const wl_interface &interface,
                    uint32_t required) {
      if (!object && version >= required && qstrcmp(type, interface.name) == 0)
        object = static_cast<std::remove_reference_t<decltype(object)>>(
            wl_registry_bind(registry, id, &interface, required));
    };
    // v4 adds keyboard focus on demand. Do not use an exclusive keyboard grab.
    bind(self.shell, zwlr_layer_shell_v1_interface, 4);
    bind(self.activation, xdg_activation_v1_interface, 1);
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
    bind(self.icons, xdg_toplevel_icon_manager_v1_interface, 1);
    bind(self.memory, wl_shm_interface, 1);
#endif
  }
  void discover() {
    if (!platform())
      return;
    display = static_cast<wl_display *>(
        platform()->nativeResourceForIntegration("wl_display"));
    if (!display)
      return;
    Handshake init(display);
    auto wrapper = init.isolate(
        static_cast<wl_display *>(wl_proxy_create_wrapper(display)));
    auto registry = wl_display_get_registry(wrapper);
    wl_proxy_wrapper_destroy(wrapper);
    static const wl_registry_listener listener{
        global, [](void *, wl_registry *, uint32_t) {}};
    wl_registry_add_listener(registry, &listener, this);
    init.flush();
    wl_registry_destroy(registry);
    Handshake::resume(shell);
    Handshake::resume(activation);
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
    Handshake::resume(icons);
    Handshake::resume(memory);
#endif
  }
  void reset() {
    if (layer)
      zwlr_layer_surface_v1_destroy(layer);
    layer = nullptr;
    panel = nullptr;
    last = {};
    closed = configured = false;
  }
  ~Native() {
    reset();
    if (shell)
      zwlr_layer_shell_v1_destroy(shell);
    if (activation)
      xdg_activation_v1_destroy(activation);
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
    clearMark();
    if (icons)
      xdg_toplevel_icon_manager_v1_destroy(icons);
    if (memory)
      wl_shm_destroy(memory);
#endif
  }

  // Anchor to the nearest corner, using margins relative to the work area.
  // With a bottom or right panel Qt may report the entire output as usable.
  // Anchoring to that same edge lets the compositor account for its panel.
  void place(QScreen *screen, const QRect &button) {
    auto widget = panel.data();
    if (!layer || !widget || closed)
      return;
    const auto area = plasmaPanel(screen, button) ? screen->geometry()
                                                  : screen->availableGeometry();
    const auto origin =
        panelOrigin(screen->geometry(), panelArea(screen, button), button,
                    widget->size(), true);
    const QRect frame(origin, widget->size());
    if (last == frame)
      return;
    last = frame;
    const bool upper = button.center().y() <= area.center().y();
    const bool left = button.center().x() <= area.center().x();
    const auto flags = (upper ? ZWLR_LAYER_SURFACE_V1_ANCHOR_TOP
                              : ZWLR_LAYER_SURFACE_V1_ANCHOR_BOTTOM) |
                       (left ? ZWLR_LAYER_SURFACE_V1_ANCHOR_LEFT
                             : ZWLR_LAYER_SURFACE_V1_ANCHOR_RIGHT);
    zwlr_layer_surface_v1_set_anchor(layer, flags);
    zwlr_layer_surface_v1_set_size(layer, frame.width(), frame.height());
    zwlr_layer_surface_v1_set_margin(layer,
                                     upper ? frame.top() - area.top() : 0,
                                     left ? 0 : area.right() - frame.right(),
                                     upper ? 0 : area.bottom() - frame.bottom(),
                                     left ? frame.left() - area.left() : 0);
    if (auto s = surface(widget->windowHandle()))
      wl_surface_commit(s);
  }
  bool attach(QWidget *widget, QScreen *screen, const QRect &button) {
    auto output = static_cast<wl_output *>(
        platform()->nativeResourceForScreen("output", screen));
    auto s = surface(widget->windowHandle());
    if (!s || !output)
      return false;
    Handshake init(display);
    auto wrapper = init.isolate(
        static_cast<zwlr_layer_shell_v1 *>(wl_proxy_create_wrapper(shell)));
    layer = zwlr_layer_shell_v1_get_layer_surface(
        wrapper, s, output, ZWLR_LAYER_SHELL_V1_LAYER_TOP, "verity-panel");
    wl_proxy_wrapper_destroy(wrapper);
    panel = widget;
    static const zwlr_layer_surface_v1_listener listener{
        [](void *data, zwlr_layer_surface_v1 *item, uint32_t serial, uint32_t,
           uint32_t) {
          auto &self = *static_cast<Native *>(data);
          zwlr_layer_surface_v1_ack_configure(item, serial);
          self.configured = true;
        },
        [](void *data, zwlr_layer_surface_v1 *) {
          auto &self = *static_cast<Native *>(data);
          self.closed = true;
          if (self.panel)
            QTimer::singleShot(0, self.panel, &QWidget::hide);
        }};
    zwlr_layer_surface_v1_add_listener(layer, &listener, this);
    // Never reserve desktop space. For Plasma, use output-relative margins
    // including its floating panel. Other desktops apply their own insets.
    zwlr_layer_surface_v1_set_exclusive_zone(
        layer, plasmaPanel(screen, button) ? -1 : 0);
    zwlr_layer_surface_v1_set_keyboard_interactivity(
        layer, ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_ON_DEMAND);
    place(screen, button);
    init.flush();
    Handshake::resume(layer);
    return configured && !closed;
  }
};

DesktopWindows::DesktopWindows() : native(std::make_unique<Native>()) {
  if (QGuiApplication::platformName().startsWith("wayland")) {
    native->discover();
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
    if (native->icons)
      qApp->installEventFilter(this);
#endif
  }
}
DesktopWindows::~DesktopWindows() = default;

void DesktopWindows::refreshIcons() {
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
  // xdg-toplevel-icon objects are immutable once applied. Replace the
  // cached buffer and update existing windows as well as future ones.
  if (!native->icons)
    return;
  native->clearMark();
  for (auto *window : QGuiApplication::topLevelWindows()) {
    window->setProperty("verityIconSent", false);
    if (window->isExposed())
      native->windowIcon(window);
  }
#endif
}
bool DesktopWindows::eventFilter(QObject *watched, QEvent *event) {
#if QT_VERSION < QT_VERSION_CHECK(6, 9, 0)
  if (event->type() == QEvent::Expose || event->type() == QEvent::Hide) {
    if (auto window = qobject_cast<QWindow *>(watched);
        window && window->isTopLevel()) {
      if (event->type() == QEvent::Expose && window->isExposed())
        native->windowIcon(window);
      else if (event->type() == QEvent::Hide)
        window->setProperty("verityIconSent", false);
    }
  }
#endif
  return QObject::eventFilter(watched, event);
}
bool DesktopWindows::layerAvailable() const { return native->shell; }

void DesktopWindows::trayPoint(int x, int y) {
  cancelLookup();
  const QPoint p(x, y);
  icon = (p != QPoint(-1, -1) && QGuiApplication::screenAt(p))
             ? QRect(p, QSize(1, 1))
             : QRect();
}
void DesktopWindows::locateTray(bool activated, std::function<void()> open) {
  const auto request = ++lookup;
  const bool x11 = qApp->platformName() == "xcb";
  if (activated && x11) {
    // Qt's X11 StatusNotifier fallback can have an empty geometry even
    // while the user is clicking the panel. Never poll the pointer.
    const auto at = QCursor::pos();
    if (auto output = QGuiApplication::screenAt(at)) {
      const auto r = output->geometry();
      icon = r.adjusted(96, 96, -96, -96).contains(at) ? QRect()
                                                       : QRect(at, QSize(1, 1));
    }
  }
  if ((!layerAvailable() && !x11) || !plasmaSession() ||
      (activated && screen({}))) {
    open();
    return;
  }
  auto message =
      QDBusMessage::createMethodCall("org.kde.plasmashell", "/PlasmaShell",
                                     "org.kde.PlasmaShell", "evaluateScript");
  message.setAutoStartService(false);
  message << QString::fromLatin1(trayGeometry);
  auto watch = new QDBusPendingCallWatcher(
      QDBusConnection::sessionBus().asyncCall(message, 250), this);
  connect(watch, &QDBusPendingCallWatcher::finished, this,
          [this, request, open = std::move(open)](QDBusPendingCallWatcher *w) {
            QDBusPendingReply<QString> reply = *w;
            w->deleteLater();
            if (request != lookup)
              return; // A newer click or manager request wins.
            auto area = reply.isError() ? QRect() : plasmaTray(reply.value());
            if (area.isValid())
              icon = area;
            open();
          });
}
QScreen *DesktopWindows::screen(const QRect &nativeIcon) const {
  const auto point = nativeIcon.isValid() ? nativeIcon : icon;
  return point.isValid() ? QGuiApplication::screenAt(point.center()) : nullptr;
}
QRect DesktopWindows::available(QScreen *output,
                                const QRect &nativeIcon) const {
  if (qApp->platformName() == "xcb")
    return xembedArea(output, nativeIcon.isValid() ? nativeIcon : icon);
  return layerAvailable() ? panelArea(output, icon)
                          : output->availableGeometry();
}
void DesktopWindows::provideToken(const QString &value) {
  if (value.size() > 4096 || value.contains(QChar::Null))
    return;
  token = value.toUtf8();
  tokenTime = QDateTime::currentMSecsSinceEpoch();
}
bool DesktopWindows::activate(QWindow *window) {
  if (!native->activation || token.isEmpty())
    return false;
  auto value = std::exchange(token, {});
  auto elapsed = QDateTime::currentMSecsSinceEpoch() - tokenTime;
  if (elapsed < 0 || elapsed > 2000)
    return false;
  if (auto s = surface(window)) {
    xdg_activation_v1_activate(native->activation, value.constData(), s);
    return true;
  }
  return false;
}

void DesktopWindows::prepare(QWidget *widget) {
  if (!layerAvailable() || native->panel || widget->isVisible())
    return;
  if (auto output = screen({})) {
    widget->setWindowFlag(Qt::BypassWindowManagerHint, true);
    widget->setScreen(output);
    widget->winId();
    if (!native->attach(widget, output, icon)) {
      native->reset();
      widget->windowHandle()->destroy();
      widget->setWindowFlag(Qt::BypassWindowManagerHint, false);
    }
  }
}
void DesktopWindows::position(QWidget *widget, const QRect &nativeIcon) {
  auto output = screen(nativeIcon);
  if (!output)
    return;
  if (qApp->platformName() == "xcb") {
    const auto point = nativeIcon.isValid() ? nativeIcon : icon;
    widget->move(panelOrigin(output->geometry(), xembedArea(output, point),
                             point, widget->size(), false));
  } else if (native->panel == widget)
    native->place(output, icon);
}
bool DesktopWindows::release(QWidget *widget) {
  if (!native->panel || native->panel != widget)
    return false;
  native->reset();
  return true;
}
