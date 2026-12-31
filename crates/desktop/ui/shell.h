#pragma once
#ifndef Q_MOC_RUN
#include "verity/src/main.cxx.h"
#endif
#include "anchor.h"
#include <QApplication>
#include <QBoxLayout>
#include <QComboBox>
#include <QDBusVariant>
#include <QDialog>
#include <QFileSystemWatcher>
#include <QGridLayout>
#include <QJsonArray>
#include <QJsonObject>
#include <QLabel>
#include <QMenu>
#include <QPointer>
#include <QProgressBar>
#include <QPushButton>
#include <QScrollArea>
#include <QSet>
#include <QStackedLayout>
#include <QSystemTrayIcon>
#include <QTimer>
#include <functional>
#include <memory>
#include <optional>
class Notifier;
class QSocketNotifier;

namespace ui {
using Callback = std::function<void()>;
struct Colors {
  QString canvas, surface, panel, raised, line, text, secondary, accent, good,
      warn, danger, tint, highlight;
};
const Colors &colors();
struct Accent {
  QString name, swatch, link;
};
const QList<Accent> &spectrumAccents();
bool isSpectrum();
QString selectionColor();
QString managerInk();
QString updateOrange();
bool isDark();
qreal textScale();
// Values used by the widget factories on the GUI thread. Dialogs use
// manager zoom. Only panel construction scopes a different scale.
extern int zoom;
int px(int logical);
void styleWindow(QWidget *window);
QComboBox *choice(QWidget *parent = nullptr);
enum class Fit { Grow, Panel, Dialog };
void fitContents(QWidget *window, int maxHeight, Fit mode);
void openingSize(QWidget *window, const QSize &minimum);
void appearance(bool dark, const QString &spectrumAccent);
QWidget *frame(const QString &role = "");
QVBoxLayout *column(QWidget *parent, int margin = 0, int gap = 0);
QHBoxLayout *line(QWidget *parent, int margin = 0, int gap = 0);
QScrollArea *scroll(QWidget *body);
QLabel *label(const QString &text, const QString &role = "", bool wrap = false);
QLabel *art(const QString &name, int size);
QWidget *selectable(const QString &text, const QString &role);
QLabel *appHeading(const QString &name, const QString &role = "h");
QLabel *symbol(const QString &name, int size, const QString &color);
QIcon glyph(const QString &name, const QString &color);
enum class Badge { Normal, Updates, Attention };
QIcon trayIcon(Badge badge);
// Multi-line controls that wrap their contents at the available width.
class LayoutButton : public QPushButton {
public:
  LayoutButton();
  QSize sizeHint() const override { return layout()->totalSizeHint(); }
  QSize minimumSizeHint() const override {
    return layout()->totalMinimumSize();
  }
  bool hasHeightForWidth() const override { return true; }
  int heightForWidth(int width) const override {
    return layout()->totalHeightForWidth(width);
  }

protected:
  void keyPressEvent(QKeyEvent *) override;
};
QPushButton *button(const QString &text, const QString &icon,
                    const QString &style, const QString &description,
                    const Callback &clicked);
void replace(QWidget *container, QWidget *child);
void stamp(QWidget *w, const QString &role);
QString localTimestamp(qint64 timestamp, const QString &format);
QString bytes(qint64 count);
QString val(const QJsonObject &o, const QString &key,
            const QString &otherwise = {});
} // namespace ui

class Shell final : public QObject {
  Q_OBJECT
public:
  explicit Shell(const QString &mode);
  ~Shell() override;
  void activate(QString mode);
  bool eventFilter(QObject *, QEvent *) override;
  void requestQuit();
  void handle(const QJsonObject &);
  bool send(const QJsonObject &);
  void command(QString key, QString id = {});
  void navigate(QString page);
  void toggle(bool fromTray = false);
  void readDocument(const QString &, const QString &);
  void viewDetails(const QJsonObject &row);
  void compareCopies(const QString &app = {});
  void review(const QJsonObject &);
  void installationOptions(const QJsonObject &);
  void reviewRemoval(const QJsonObject &);
  void reviewFiles(const QJsonObject &);
  void showBackups(const QJsonObject &);
  void notify(const QString &);
  void refreshViews();
  void message(const QString &, bool error = false);
  void setting(QString key, QJsonValue value, QString app = {});
  QWidget *parentWindow() const;
  QJsonObject state;
  QPointer<QWidget> compact, manager;
  QPointer<QDialog> popup, stopPrompt;
  QPointer<QProgressBar> progress;
  QPointer<QLabel> stage;
  QPointer<QPushButton> cancel;
  QSystemTrayIcon tray;
  QString page = "Applications", filter = "All";
  bool working = false, quitting = false, canCancel = false, slim = false;
  QString notice;
  bool noticeError = false;
public slots:
  void notificationAction(uint id, const QString &action);
  void sleepChanged(bool asleep);
  void desktopChoice(const QString &group, const QString &key,
                     const QDBusVariant &setting);

private:
#ifndef Q_MOC_RUN
  rust::Box<Engine> engine;
#endif
  QMenu menu;
  DesktopWindows windows;
  std::unique_ptr<Notifier> notifier;
  ui::Badge trayBadge = ui::Badge::Normal;
  void summon(QWidget *);
  QAction *checkAction = nullptr, *batchAction = nullptr,
          *panelAction = nullptr;
  struct ViewPosition {
    QString key;
    int value = 0;
    int offset = -1;
  };
  std::optional<ViewPosition> panelPosition, managerPosition;
  QTimer dismissTimer, noticeTimer, savedTimer, changes;
  QPointer<QStackedLayout> settingsHint;
  QString savedText;
  QFileSystemWatcher observer;
  void watchUpdates();
  void watchActivity();
  void scheduleActivity();
  void activateApp(const QJsonObject &);
  void reactivateManager();
  quint64 activationNumber = 0;
  QTimer activityPoll, activityChanged;
  QHash<int, QSocketNotifier *> processWatches;
  QMenu *pauseMenu = nullptr;
  QAction *resumeAction = nullptr;
  QWidget *pauseControl(const QString &app = {});
  QString pauseLabel(qint64 until) const;
  QString when(qint64 timestamp) const;
  QString distance(qint64 timestamp) const;
  QSet<QString> expandedChecks;
  QSet<qint64> expandedHistory;
  qint64 dismissedAt = 0;
  uint lastNotification = 0;
  bool initialDark = false, rendering = false;
  uint portalScheme = 0;
  bool portalReducedMotion = false;
  void readAppearance(const QString &key, bool legacy = false);
  bool previousActive = false;
  void showPanel(bool activated = false);
  void presentPanel();
  void positionPanel();
  void fitManager(bool initial);
  bool small = false;
  void makeTray();
  void updateTray();
  void paintTheme();
  void showProgress(const QJsonObject &);
  void complete(const QJsonObject &);
  void savePosition(QWidget *target, bool panel);
  void refresh(QWidget *target, bool panel);
  QWidget *panelView();
  QWidget *managerView();
  QWidget *applications();
  QWidget *settings();
  QWidget *history();
  QWidget *about();
  void appendApplication(QGridLayout *, int, const QJsonObject &, bool panel);
  QWidget *statusLine();
  QString dismissedLogin;
  QString warningText() const;
  QWidget *banner();
  QWidget *failureLink();
  QDialog *dialog(QString title, int width);
  void present(QDialog *);
  void reviewShortcut(bool add);
  void reviewLogin();
  void ask(const QString &, const QString &, const QString &, ui::Callback);
};
