#pragma once
#include <QObject>
#include <QRect>
#include <functional>
#include <memory>

class QScreen;
class QWidget;
class QWindow;

// The ordinary XDG window remains available when a host supplies no useful
// geometry, or the compositor doesn't support non-exclusive layer surfaces.
class DesktopWindows final : public QObject {
public:
  DesktopWindows();
  ~DesktopWindows() override;
  bool layerAvailable() const;
  void refreshIcons();
  void trayPoint(int x, int y);
  void locateTray(bool activated, std::function<void()> open);
  void cancelLookup() { ++lookup; }
  QScreen *screen(const QRect &nativeIcon) const;
  QRect available(QScreen *output, const QRect &nativeIcon) const;
  void provideToken(const QString &value);
  bool activate(QWindow *window);
  void prepare(QWidget *widget);
  void position(QWidget *widget, const QRect &nativeIcon);
  bool release(QWidget *widget);
  bool eventFilter(QObject *, QEvent *) override;

private:
  struct Native;
  std::unique_ptr<Native> native;
  QRect icon;
  quint64 lookup = 0;
  QByteArray token;
  qint64 tokenTime = 0;
};
