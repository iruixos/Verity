#pragma once
#include <QDBusArgument>
#include <QDBusObjectPath>
#include <QDBusVariant>
#include <QObject>
#include <QPointer>
#include <QVariantMap>
#include <functional>

class QAction;
class QMenu;
class QSystemTrayIcon;
class DesktopWindows;

// The tray uses network-order ARGB. Desktop notification images use RGBA.
QVariantMap notificationHints();

struct TrayImage {
  int width = 0, height = 0;
  QByteArray bytes;
};
struct TrayTip {
  QString name;
  QList<TrayImage> images;
  QString title, description;
};
struct MenuItem {
  int id = 0;
  QVariantMap properties;
};
struct MenuLayout {
  MenuItem item;
  QList<QDBusVariant> children;
};
struct MenuEvent {
  int id = 0;
  QString name;
  QDBusVariant data;
  uint timestamp = 0;
};
Q_DECLARE_METATYPE(TrayImage)
Q_DECLARE_METATYPE(TrayTip)
Q_DECLARE_METATYPE(MenuItem)
Q_DECLARE_METATYPE(MenuLayout)
Q_DECLARE_METATYPE(MenuEvent)

// Read-only D-Bus representation of the very same actions as the native
// Qt menu. A remote click only invokes a known, visible, enabled action.
class TrayMenu final : public QObject {
  Q_OBJECT
  Q_CLASSINFO("D-Bus Interface", "com.canonical.dbusmenu")
  Q_PROPERTY(uint Version READ version CONSTANT)
  Q_PROPERTY(QString TextDirection READ direction CONSTANT)
  Q_PROPERTY(QString Status READ status CONSTANT)
  Q_PROPERTY(QStringList IconThemePath READ themePath CONSTANT)
public:
  explicit TrayMenu(QMenu &);
  uint version() const { return 4; }
  QString direction() const;
  QString status() const { return "normal"; }
  QStringList themePath() const { return {}; }
public slots:
  uint GetLayout(int parent, int depth, const QStringList &properties,
                 MenuLayout &layout);
  QList<MenuItem> GetGroupProperties(const QList<int> &ids,
                                     const QStringList &properties);
  QDBusVariant GetProperty(int id, const QString &name);
  void Event(int id, const QString &name, const QDBusVariant &data,
             uint timestamp);
  QList<int> EventGroup(const QList<MenuEvent> &events);
  bool AboutToShow(int);
  QList<int> AboutToShowGroup(const QList<int> &ids, QList<int> &errors);
signals:
  void LayoutUpdated(uint revision, int parent);

private:
  QList<QPointer<QAction>> actions;
  uint revision = 1;
  bool queued = false;
  void index(QMenu *);
  MenuItem item(int id, const QStringList &names) const;
  MenuLayout tree(int id, int depth, const QStringList &names) const;
  bool trigger(int id, const QString &name);
};

// Qt's QSystemTrayIcon signal discards Activate(x,y). Export the standard
// item on layer-shell desktops so the compositor gets the correct output
// and panel edge, without querying or polling the global pointer.
class Notifier final : public QObject {
  Q_OBJECT
  Q_CLASSINFO("D-Bus Interface", "org.kde.StatusNotifierItem")
  Q_PROPERTY(QString Category READ category CONSTANT)
  Q_PROPERTY(QString Id READ id CONSTANT)
  Q_PROPERTY(QString Title READ title CONSTANT)
  Q_PROPERTY(QString Status READ status CONSTANT)
  Q_PROPERTY(uint WindowId READ windowId CONSTANT)
  Q_PROPERTY(QString IconName READ empty CONSTANT)
  Q_PROPERTY(QList<TrayImage> IconPixmap READ images)
  Q_PROPERTY(QString IconThemePath READ empty CONSTANT)
  Q_PROPERTY(QString OverlayIconName READ empty CONSTANT)
  Q_PROPERTY(QList<TrayImage> OverlayIconPixmap READ none CONSTANT)
  Q_PROPERTY(QString AttentionIconName READ empty CONSTANT)
  Q_PROPERTY(QList<TrayImage> AttentionIconPixmap READ none CONSTANT)
  Q_PROPERTY(QString AttentionMovieName READ empty CONSTANT)
  Q_PROPERTY(TrayTip ToolTip READ tip)
  Q_PROPERTY(bool ItemIsMenu READ itemIsMenu CONSTANT)
  Q_PROPERTY(QDBusObjectPath Menu READ menuPath CONSTANT)
public:
  Notifier(DesktopWindows &, QSystemTrayIcon &, QMenu &,
           std::function<void(bool)>);
  ~Notifier() override;
  bool start();
  void update();
  QString category() const { return "ApplicationStatus"; }
  QString id() const { return "org.iruixos.verity"; }
  QString title() const { return "Verity"; }
  // Plasma animates NeedsAttention even for static artwork. Keep the badge
  // on the regular icon without asking the host to animate it.
  QString status() const { return "Active"; }
  uint windowId() const { return 0; }
  QString empty() const { return {}; }
  QList<TrayImage> images() const { return pixmaps; }
  QList<TrayImage> none() const { return {}; }
  TrayTip tip() const;
  bool itemIsMenu() const { return false; }
  QDBusObjectPath menuPath() const { return QDBusObjectPath("/MenuBar"); }
public slots:
  void Activate(int x, int y);
  void SecondaryActivate(int x, int y);
  void ContextMenu(int x, int y);
  void Scroll(int delta, const QString &orientation);
  void ProvideXdgActivationToken(const QString &value);
signals:
  void NewIcon();
  void NewAttentionIcon();
  void NewStatus(const QString &status);
  void NewToolTip();

private:
  void registerItem();
  DesktopWindows &windows;
  QSystemTrayIcon &tray;
  TrayMenu menu;
  std::function<void(bool)> open;
  QList<TrayImage> pixmaps;
  QString description;
  qint64 iconKey = 0;
  bool registered = false;
};
