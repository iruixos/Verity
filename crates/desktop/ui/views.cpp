#include "brandcredit.hpp"
#include "shell.h"
#include <QAbstractItemView>
#include <QAccessible>
#include <QCheckBox>
#include <QComboBox>
#include <QDateTime>
#include <QDir>
#include <QFileDialog>
#include <QKeyEvent>
#include <QPainter>
#include <QPropertyAnimation>
#include <QScrollBar>
#include <QStyleOptionButton>
#include <QStylePainter>
#include <QTimer>
using namespace ui;

namespace {
// The tray can be a layer-shell surface, not an xdg_toplevel. Qt 6.4
// otherwise maps a tooltip as an independent, focusable Verity window.
// Keep the normal tooltip delay, accessible names and hit targets, but
// paint the hint inside the panel without creating a native surface.
class PanelHint final : public QLabel {
public:
  explicit PanelHint(QWidget *panel) : QLabel(panel) {
    setObjectName("panelHint");
    setAttribute(Qt::WA_TransparentForMouseEvents);
    setTextFormat(Qt::PlainText);
    hide();
    expire.setSingleShot(true);
    connect(&expire, &QTimer::timeout, this, &QWidget::hide);
    for (auto control : panel->findChildren<QWidget *>())
      if (!control->toolTip().isEmpty())
        control->installEventFilter(this);
    panel->installEventFilter(this);
    for (auto sc : panel->findChildren<QScrollArea *>())
      connect(sc->verticalScrollBar(), &QScrollBar::valueChanged, this,
              &QWidget::hide);
  }

private:
  QPointer<QWidget> source;
  QTimer expire;
  bool eventFilter(QObject *object, QEvent *event) override {
    if (event->type() == QEvent::ToolTip) {
      auto control = static_cast<QWidget *>(object);
      auto panel = parentWidget();
      if (control == panel || !control->isVisible() ||
          control->toolTip().isEmpty())
        return false;
      source = control;
      const QRect anchor(control->mapTo(panel, QPoint()), control->size());
      ensurePolished();
      const int gap = qMax(4, fontMetrics().height() / 3);
      const auto text = control->toolTip();
      // Tooltip strings are plain text escaped for Qt's rich-text detection.
      const auto plain = QString(text)
                             .replace("&lt;", "<")
                             .replace("&gt;", ">")
                             .replace("&quot;", "\"")
                             .replace("&amp;", "&");
      setText(fontMetrics().elidedText(
          plain, Qt::ElideMiddle,
          qMax(1, panel->width() - gap * 2 - fontMetrics().height() * 2)));
      resize(sizeHint().boundedTo(panel->size() - QSize(gap * 2, gap * 2)));
      const int x = anchor.center().x() - width() / 2;
      int y = anchor.bottom() + gap;
      if (y + height() > panel->height() - gap)
        y = anchor.top() - gap - height();
      move(qBound(gap, x, panel->width() - width() - gap),
           qBound(gap, y, panel->height() - height() - gap));
      raise();
      show();
      expire.start(8000);
      event->accept();
      return true;
    }
    if ((object == source || object == parentWidget()) &&
        (event->type() == QEvent::Leave || event->type() == QEvent::Hide ||
         event->type() == QEvent::KeyPress ||
         event->type() == QEvent::MouseButtonPress ||
         event->type() == QEvent::WindowDeactivate))
      hide();
    return false;
  }
};
QWidget *divider() { return frame("divider"); }
const QStringList sections{"General", "Release channels and installations",
                           "Downloads and verification"};

QList<QWidget *> settingGroups(QScrollArea *sc) {
  QList<QWidget *> groups;
  for (int n = 0; n < sc->widget()->layout()->count(); ++n) {
    auto box = sc->widget()->layout()->itemAt(n)->widget();
    if (box && box->property("sectionTitle").isValid())
      groups.append(box);
  }
  return groups;
}

void jumpTo(QScrollArea *sc, int section) {
  if (auto group = settingGroups(sc).value(section)) {
    auto heading = group->findChild<QLabel *>();
    if (heading)
      heading->setFocus(Qt::OtherFocusReason);
    sc->verticalScrollBar()->setValue(group->y());
  }
}

// One grid per list. Missing controls leave their column empty so shorter
// labels, filters and the self-monitor row never shift neighbouring columns.
enum AppColumn { Logo, Name, Version, Status, Action, Launch, Columns };
QGridLayout *applicationGrid(bool panel, bool narrow) {
  auto grid = new QGridLayout;
  grid->setObjectName(panel ? "panelRows" : "managerRows");
  grid->setContentsMargins(0, 0, 0, 0);
  grid->setHorizontalSpacing(px(panel ? 6 : 10));
  grid->setVerticalSpacing(0);
  grid->setColumnStretch(Name, 11);
  if (!narrow) {
    grid->setColumnStretch(Version, 10);
    grid->setColumnStretch(Status, 9);
    grid->setColumnMinimumWidth(Status, px(124));
  }
  grid->setColumnMinimumWidth(Launch, px(30));
  return grid;
}
QWidget *pair(const QString &title, const QString &caption,
              const QString &size = "h") {
  auto w = frame();
  auto v = column(w, 0, 3);
  v->addWidget(label(title, size, true));
  v->addWidget(label(caption, "small", true));
  return w;
}
QWidget *stat(const QString &name, int count, const QString &icon,
              const QString &role, const QString &tone, bool compact) {
  auto w = frame("stat");
  w->setProperty("tone", role);
  auto l = column(w, compact ? 7 : 11, 3);
  auto top = line(nullptr, 0, 5);
  top->addWidget(label(name, compact ? "small" : "meta", compact), 1);
  if (!compact)
    top->addWidget(symbol(icon, 15, tone));
  l->addLayout(top);
  l->addWidget(label(QString::number(count), role));
  return w;
}
QComboBox *combo(QString name, const QStringList &labels, int index,
                 std::function<void(int)> fn) {
  auto c = choice();
  c->setAccessibleName(name);
  c->setCursor(Qt::PointingHandCursor);
  c->addItems(labels);
  c->setCurrentIndex(index);
  c->ensurePolished();
  c->setFixedWidth(
      px(qMax(140, c->fontMetrics().horizontalAdvance("Every 12 hours") + 48)));
  stamp(c, name);
  QObject::connect(c, &QComboBox::activated, c, fn);
  return c;
}
class Switch final : public QCheckBox {
public:
  explicit Switch(QString caption, bool on, std::function<void(bool)> fn) {
    setAccessibleName(caption);
    stamp(this, caption);
    setChecked(on);
    setCursor(Qt::PointingHandCursor);
    setFixedSize(px(48), px(30));
    setFocusPolicy(Qt::StrongFocus);
    connect(this, &QCheckBox::toggled, this, fn);
  }
  void paintEvent(QPaintEvent *) override {
    QPainter p(this);
    p.scale(width() / 48., height() / 30.);
    p.setRenderHint(QPainter::Antialiasing);
    p.setPen(Qt::NoPen);
    if (isSpectrum())
      p.setBrush(isChecked() ? QColor(selectionColor()) : QColor("#9faad3"));
    else
      p.setBrush(isChecked() ? QColor(isDark() ? "#ce387f" : "#b32e6d")
                             : QColor(isDark() ? "#767682" : "#73737f"));
    p.drawRoundedRect(QRectF(4, 4, 40, 22), 11, 11);
    p.setBrush(isSpectrum() ? QColor("#0a0b16") : Qt::white);
    p.drawEllipse(QRectF(isChecked() ? 25 : 7, 7, 16, 16));
    if (hasFocus()) {
      p.setPen(QPen(QColor(colors().highlight), 2));
      p.setBrush(Qt::NoBrush);
      p.drawRoundedRect(QRectF(1, 1, 46, 28), 14, 14);
    }
  }
  bool hitButton(const QPoint &pos) const override {
    return rect().contains(pos);
  }
};
QWidget *settingRow(QString title, QString details, QWidget *control) {
  auto w = frame();
  auto l = line(w, 11, 10);
  l->addWidget(pair(title, details), 1);
  l->addWidget(control);
  return w;
}
// Keep the heading as one native, checkable tab stop. The controls inside
// the disclosure are separate siblings so the release selector stays usable
// even when the rest of an application's settings are tucked away.
QPushButton *disclosure(QWidget *heading, QWidget *details, const QString &key,
                        const QString &name, const QString &description,
                        bool expanded, std::function<void(bool)> changed) {
  auto toggle = new LayoutButton;
  toggle->setObjectName("disclosure");
  toggle->setAccessibleName(name);
  stamp(toggle, key);
  toggle->setCheckable(true);
  toggle->setChecked(expanded);
  auto row = line(toggle, 9, 8);
  heading->setAttribute(Qt::WA_TransparentForMouseEvents);
  row->addWidget(heading, 1);
  auto arrow = symbol("down", 14, colors().secondary);
  arrow->setAttribute(Qt::WA_TransparentForMouseEvents);
  row->addWidget(arrow);
  auto indicate = [toggle, arrow, down = arrow->pixmap(),
                   description](bool open) {
    arrow->setPixmap(open ? down : down.transformed(QTransform().rotate(-90)));
    toggle->setAccessibleDescription((open ? "Expanded. " : "Collapsed. ") +
                                     description);
  };
  indicate(expanded);
  if (!expanded)
    details->hide();
  QObject::connect(toggle, &QPushButton::toggled, details, [=](bool open) {
    indicate(open);
    changed(open);
    details->setVisible(open);
    if (!open)
      return;
    // A row at the bottom of the viewport may otherwise look unresponsive.
    QTimer::singleShot(0, details, [toggle, details] {
      if (!details->isVisible())
        return;
      for (auto parent = details->parentWidget(); parent;
           parent = parent->parentWidget())
        if (auto sc = qobject_cast<QScrollArea *>(parent)) {
          const auto top = toggle->mapTo(sc->viewport(), QPoint()).y();
          const auto bottom =
              details->mapTo(sc->viewport(), QPoint()).y() + details->height();
          auto bar = sc->verticalScrollBar();
          bar->setValue(bar->value() +
                        qMin(top, qMax(0, bottom - sc->viewport()->height())));
          break;
        }
    });
  });
  return toggle;
}
void empty(QVBoxLayout *layout, const QString &title, const QString &subtitle) {
  auto box = frame("card");
  auto l = column(box, 22, 7);
  auto a = label(title, "subtitle", true);
  a->setAlignment(Qt::AlignCenter);
  auto b = label(subtitle, "meta", true);
  b->setAlignment(Qt::AlignCenter);
  l->addWidget(a);
  l->addWidget(b);
  layout->addWidget(box);
}
QString statusRole(const QJsonObject &r) {
  if (r["current"].toBool())
    return "good";
  if (r["canUpdate"].toBool())
    return "accent";
  if (r["pending"].toBool() || !val(r, "error").isEmpty() ||
      val(r, "status") == "Version unknown")
    return "warning";
  return "meta";
}
} // namespace

QString Shell::warningText() const {
  auto warning = val(state, "warning");
  if (!warning.isEmpty())
    return warning;
  auto login = val(state, "loginNotice");
  return login == dismissedLogin ? QString() : login;
}

QWidget *Shell::banner() {
  auto w = frame("notice");
  auto l = line(w, 8, 7);
  auto text = notice.isEmpty() ? warningText() : notice;
  l->addWidget(
      symbol(noticeError || notice.isEmpty() ? "warn" : "checkcircle", 16,
             noticeError || notice.isEmpty() ? colors().warn : colors().good));
  l->addWidget(label(text, noticeError ? "warning" : "meta", true), 1);
  if (!notice.isEmpty())
    l->addWidget(button("", "close", "icon", "Dismiss message", [this] {
      noticeTimer.stop();
      notice.clear();
      refreshViews();
    }));
  else if (val(state, "warning").isEmpty()) {
    if (!working && state.value("loginReview").isObject())
      l->addWidget(button("Review…", "", "quiet", "Review login shortcut",
                          [this] { reviewLogin(); }));
    l->addWidget(button("", "close", "icon",
                        "Dismiss login notice for this session", [this, text] {
                          dismissedLogin = text;
                          updateTray();
                          refreshViews();
                        }));
  }
  return w;
}
QWidget *Shell::failureLink() {
  const auto count = state["unreadFailures"].toInt();
  const auto title = QString("%1 failed action%2 · View history")
                         .arg(count)
                         .arg(count == 1 ? "" : "s");
  auto link = button(title, "warn", "failure", title, [this] {
    navigate("History");
    // An older failed action can be below dozens of newer successful ones.
    // Focus its summary without acknowledging it on the user's behalf.
    auto id = state["historySequence"].toInteger();
    for (const auto &entry : state["history"].toArray()) {
      if (managerPosition && entry.toObject()["needs_review"].toBool()) {
        managerPosition->key = "history-" + QString::number(id);
        managerPosition->offset = 0;
        break;
      }
      --id;
    }
  });
  link->setIcon(glyph("warn", colors().warn));
  return link;
}
QWidget *Shell::statusLine() {
  auto w = frame();
  auto row = line(w, 0, 5);
  auto t = state.value("last").toInteger();
  const int failed = state.value("failed").toInt();
  auto dot = label("●", !t                                        ? "meta"
                        : failed || state.value("stale").toBool() ? "warning"
                                                                  : "good");
  row->addWidget(dot);
  QString status = distance(t);
  if (t && failed)
    status += QString(" · %1 unavailable").arg(failed);
  if (state.value("checking").toBool() || state.value("stale").toBool() ||
      state.value("rateLimited").toBool() || (!t && !state.isEmpty()))
    status = val(state, "status", "Starting…");
  if (state.value("rateLimited").toBool())
    status = "Rate limit · " + when(state.value("retry").toInteger());
  if (state.value("paused").toBool() && !state.value("checking").toBool()) {
    status = pauseLabel(state.value("pauseAll").toInteger());
    dot->setText("Ⅱ");
  }
  auto fresh = label(status, "small", true);
  fresh->setToolTip("Last successful check · " + when(t));
  row->addWidget(fresh, 1);
  if (state.value("paused").toBool())
    row->addWidget(pauseControl());
  row->addWidget(button("", "history", "icon", "Update history",
                        [this] { navigate("History"); }));
  row->addWidget(
      button("", "power", "icon", "Quit Verity", [this] { requestQuit(); }));
  return w;
}
QWidget *Shell::panelView() {
  auto body = frame("compact");
  auto root = column(body);
  auto top = line(nullptr, 0, 6);
  top->setContentsMargins(px(13), px(11), px(10), px(10));
  top->addWidget(art("verity", 34));
  top->addWidget(pair("Verity", "Verified. Current. Connected.", "brand"), 1);
  const bool busy = working || state.value("checking").toBool() ||
                    state.value("rateLimited").toBool() || state.isEmpty();
  auto check = button("", "refresh", "icon", "Check for updates",
                      [this] { command("check"); });
  check->setEnabled(!busy);
  stamp(check, "check");
  top->addWidget(check);
  auto settingsButton = button("", "settings", "icon", "Settings",
                               [this] { navigate("Settings"); });
  top->addWidget(settingsButton);
  top->addWidget(button("", "close", "icon", "Dismiss compact panel",
                        [this] { compact->hide(); }));
  root->addLayout(top);

  auto main = column(nullptr, 0, 7);
  main->setContentsMargins(px(12), 0, px(12), 0);
  if (isSpectrum())
    main->addWidget(frame("spectrumRule"));
  auto summary = frame("summary");
  auto s = line(summary, 10, 8);
  int n = state.value("pending").toInt(),
      ready = state.value("eligible").toInt();
  const bool failed = state.value("failed").toInt() > 0;
  const bool checking = state.value("checking").toBool();
  auto rows = state.value("rows").toArray();
  QString headline =
      n ? QString("%1 update%2 available").arg(n).arg(n == 1 ? "" : "s")
        : "No pending updates";
  QString caption = n == ready ? "Ready to review"
                    : n == 1   ? "Needs individual review"
                               : QString("%1 ready · %2 %3 review")
                                     .arg(ready)
                                     .arg(n - ready)
                                     .arg(n - ready == 1 ? "needs" : "need");
  if (state.isEmpty()) {
    headline = "Starting Verity…";
    caption = "Reading local installations";
  } else if (checking) {
    headline = "Checking releases…";
    caption = "Official GitHub releases";
  } else if (state.value("rateLimited").toBool()) {
    headline = "GitHub rate limited";
    caption = "Retry " + when(state.value("retry").toInteger());
  } else if (state["paused"].toBool() && !n) {
    headline = "All checks paused";
    caption = "Resume in Settings";
  } else if (state["unqueried"].toBool()) {
    headline = "Not checked yet";
    caption = "Check for releases to get started";
  } else if (failed && !n) {
    headline = val(state, "status");
    caption = state.value("stale").toBool() ? "Last known releases"
                                            : "Some checks unavailable";
  } else if (!n && !failed) {
    int installable = 0;
    for (auto item : rows)
      if (item.toObject()["canInstall"].toBool())
        installable++;
    caption = installable ? QString("%1 available to install").arg(installable)
                          : "Review individual releases";
    if (state.value("current").toInt() == state.value("installed").toInt() &&
        state.value("installed").toInt()) {
      headline = "You’re up to date";
      if (!installable)
        caption = "All installed apps match their channels";
    }
  }
  const bool neutral = state["unqueried"].toBool() ||
                       state["paused"].toBool() || state.isEmpty();
  s->addWidget(symbol(checking || neutral ? "refresh"
                      : n                 ? "up"
                      : failed            ? "warn"
                                          : "checkcircle",
                      20,
                      neutral || checking ? colors().secondary
                      : n                 ? colors().accent
                      : failed            ? colors().warn
                                          : colors().good));
  s->addWidget(pair(headline, caption), 1);
  if (ready > 0) {
    auto update = button("Update all", "download", "primary",
                         "Review all eligible updates",
                         [this] { command("review", "all"); });
    update->setEnabled(!busy);
    stamp(update, "batch");
    s->addWidget(update);
  }
  main->addWidget(summary);
  if (state["unreadFailures"].toInt())
    main->addWidget(failureLink());
  if (!notice.isEmpty() || !warningText().isEmpty())
    main->addWidget(banner());
  auto info = line(nullptr);
  info->setContentsMargins(px(2), px(3), px(2), 0);
  info->addWidget(label("Applications", "small"));
  info->addStretch();
  info->addWidget(label(
      QString("%1 installed").arg(state.value("installed").toInt()), "small"));
  main->addLayout(info);
  root->addLayout(main);
  auto apps = frame();
  auto list = column(apps, 0, 0);
  list->setContentsMargins(px(13), px(1), px(12), px(4));
  auto grid = applicationGrid(true, true);
  for (int n = 0; n < rows.size(); n++)
    appendApplication(grid, n, rows[n].toObject(), true);
  list->addLayout(grid);
  list->addStretch();
  auto entries = scroll(apps);
  entries->setAccessibleName("Application shortcuts");
  root->addWidget(entries, 1);
  auto footer = frame("footer");
  auto bottom = column(footer, 0, 4);
  bottom->setContentsMargins(px(12), px(9), px(12), px(6));
  auto open =
      button("Open application manager", "cube", "manager",
             "Open application manager", [this] { navigate("Applications"); });
  auto arrow = symbol("arrow", 16, managerInk());
  arrow->setAttribute(Qt::WA_TransparentForMouseEvents);
  auto direction = line(open, 0, 0);
  direction->setContentsMargins(0, 0, px(11), 0);
  direction->addStretch();
  direction->addWidget(arrow);
  stamp(open, "manager");
  bottom->addWidget(open);
  bottom->addWidget(statusLine());
  root->addWidget(footer);
  new PanelHint(body);
  return body;
}

void Shell::appendApplication(QGridLayout *grid, int index,
                              const QJsonObject &r, bool panel) {
  const bool narrow = panel || slim;
  const int line1 = index * 6 + 1, line2 = line1 + 2;
  const int pad = px(panel ? 9 : 16);
  if (index)
    grid->addWidget(divider(), line1 - 2, Logo, 1, Columns);
  grid->setRowMinimumHeight(line1 - 1, pad);
  grid->setRowMinimumHeight(line1 + 1, px(3));
  grid->setRowMinimumHeight(line2 + 1, pad);
  auto cell = [&](QWidget *w, AppColumn col, Qt::Alignment align) {
    grid->addWidget(w, line1, col, 3, 1, align);
  };
  auto app = val(r, "app"), id = val(r, "id"), status = val(r, "status"),
       method = val(r, "method"), place = val(r, "place");
  const bool installed = r["installed"].toBool(),
             pending = r["pending"].toBool(),
             canInstall = r["canInstall"].toBool(),
             canUpdate = r["canUpdate"].toBool(),
             multiple = r["copies"].toInt() > 1;
  auto local = val(r, "local"), latest = val(r, "latest");
  cell(art(val(r, "slug"), panel ? 32 : 36), Logo, Qt::AlignCenter);
  auto name = button(app, "", "name", "Details for " + app + " · " + place,
                     [this, r] { viewDetails(r); });
  const bool running = r["running"].toBool(), show = r["show"].toBool();
  name->setAccessibleDescription(status + " · " + method +
                                 (running ? " · Running" : ""));
  if (running) {
    name->setLayoutDirection(Qt::RightToLeft);
    name->setIcon(glyph("running", colors().good));
    name->setIconSize(QSize(px(10), px(10)));
    name->setToolTip(app + " is running");
  }
  stamp(name, "details-" + id);
  // The trailing running glyph reverses the button's internal icon order.
  // Keep the cell anchored to the same edge as every other app name.
  grid->addWidget(name, line1, Name,
                  Qt::AlignAbsolute | Qt::AlignLeft | Qt::AlignTop);

  QString caption = method == "Verity" ? "Release monitor" : method;
  QString copy = QString("Copy %1 · ").arg(r["copy"].toInt());
  auto edition = val(r, "architecture");
  if (edition == "x86_64-system-qt")
    edition = "System Qt";
  if (edition == "x86_64-system-libs")
    edition = "System libraries";
  if (narrow) {
    caption = installed ? local : QString("Not installed");
    if (pending)
      caption += " → " + latest;
    else if (!installed && canInstall)
      caption += " · " + latest;
    else
      caption += " · " + (r["current"].toBool() ? val(r, "channel") : status);
    if (multiple)
      caption += "\n" + copy + (edition.isEmpty() ? method : edition);
  } else {
    if (multiple) {
      caption = copy + (method == "Standalone AppImage" ? QString("AppImage")
                                                        : method);
      if (!edition.isEmpty())
        caption += " · " + edition;
    }
    QString text = installed ? local : val(r, "latest", "—");
    if (installed && !latest.isEmpty() && local != latest)
      text += pending ? " → " + latest : " · " + latest;
    auto version = label(text, pending ? "versionOffer" : "version", true);
    version->setToolTip(text.toHtmlEscaped());
    version->ensurePolished();
    name->ensurePolished();
    int inset = qMax(
        0, (name->sizeHint().height() - version->fontMetrics().height()) / 2);
    version->setContentsMargins(0, px(inset), 0, px(inset));
    grid->addWidget(version, line1, Version, Qt::AlignTop);
    auto channel = val(r, "channel");
    if (running)
      channel += " · Running";
    grid->addWidget(label(channel, "small", true), line2, Version,
                    Qt::AlignTop);

    auto group = frame();
    auto stateLine = line(group, 0, 5);
    auto role = statusRole(r);
    auto tint = role == "good"      ? colors().good
                : role == "accent"  ? colors().accent
                : role == "warning" ? colors().warn
                                    : colors().secondary;
    auto glyph = r["current"].toBool()                        ? "checkcircle"
                 : pending                                    ? "up"
                 : canInstall                                 ? "download"
                 : r["paused"].toBool() || r["held"].toBool() ? "clock"
                 : role == "warning"                          ? "warn"
                                                              : "info";
    stateLine->addWidget(symbol(glyph, 15, tint));
    auto stateLabel = label(status, role);
    stateLabel->setAlignment(Qt::AlignLeft | Qt::AlignVCenter);
    stateLine->addWidget(stateLabel, 1);
    cell(group, Status, Qt::AlignVCenter);
  }
  auto sub = label(caption, "small", true);
  // Match the transparent focus border around the app-name button.
  sub->setContentsMargins(px(2), 0, 0, 0);
  sub->setToolTip(place.toHtmlEscaped());
  grid->addWidget(sub, line2, Name, Qt::AlignTop);

  if (canInstall || canUpdate || pending) {
    QString caption = canInstall ? "Install" : "Review";
    auto action = button(caption,
                         canInstall  ? "download"
                         : canUpdate ? "up"
                                     : "external",
                         canInstall || (!panel && canUpdate) ? "primary" : "",
                         caption + " " + app + (multiple ? " · " + place : ""),
                         [this, r, id, canInstall, canUpdate] {
                           if (canInstall || canUpdate)
                             command("review", id);
                           else
                             viewDetails(r);
                         });
    action->setEnabled(
        !working &&
        !(state.value("checking").toBool() && (canInstall || canUpdate)) &&
        !((canInstall || canUpdate) && state.value("rateLimited").toBool()));
    stamp(action, "action-" + id);
    action->ensurePolished();
    auto metrics = action->fontMetrics();
    action->setFixedWidth(
        px(qMax(84, qMax(metrics.horizontalAdvance("Review"),
                         metrics.horizontalAdvance("Install")) +
                        45)));
    cell(action, Action, Qt::AlignRight | Qt::AlignVCenter);
  } else if (panel && r["current"].toBool()) {
    auto done = symbol("checkcircle", 16, colors().good);
    done->setAccessibleName(status);
    auto slot = frame();
    slot->setFixedSize(px(30), px(30));
    line(slot)->addWidget(done, 0, Qt::AlignCenter);
    cell(slot, Action, Qt::AlignRight | Qt::AlignVCenter);
  } else {
    auto info = button("", "info", "icon", app + " · " + status,
                       [this, r] { viewDetails(r); });
    stamp(info, "info-" + id);
    cell(info, Action, Qt::AlignRight | Qt::AlignVCenter);
  }
  if (r["canLaunch"].toBool()) {
    auto description =
        show ? "Show " + app +
                   (running ? " · " + place : " · another copy is running")
             : "Launch " + app + " · " + place;
    auto launch = button(
        "", show ? "show" : "play", "icon", description, [this, id, show] {
          send({{"cmd", "launch"}, {"id", id}, {"show", show}});
        });
    if (show)
      launch->setIcon(glyph("show", colors().good));
    stamp(launch, "launch-" + id);
    launch->setEnabled(!working);
    cell(launch, Launch, Qt::AlignCenter);
  }
}

QWidget *Shell::managerView() {
  auto body = frame("body");
  auto root = line(body);
  auto side = frame("side");
  side->setFixedWidth(px(slim ? 66 : 168));
  auto nav = column(side, 10, 5);
  auto brand = line(nullptr, 0, 7);
  brand->setContentsMargins(px(slim ? 0 : 6), px(4), 0, px(16));
  brand->addWidget(art("verity", 32), 0, Qt::AlignCenter);
  if (!slim) {
    brand->addWidget(label("Verity", "brand"));
    brand->addStretch();
  }
  nav->addLayout(brand);
  const bool shortSidebar = manager->height() < px(490);
  const bool collapsed = slim || shortSidebar;
  QList<QAbstractButton *> shortcuts;
  QPushButton *settingsButton = nullptr;
  for (auto [target, icon] : std::initializer_list<std::pair<QString, QString>>{
           {"Applications", "cube"},
           {"History", "history"},
           {"Settings", "settings"},
           {"About", "info"}}) {
    auto jump = button(
        slim ? "" : target, icon, page == target ? "selected" : "nav", target,
        [this, target] {
          if (target == "Settings" && page == "Settings" &&
              manager->property("compactSections").toBool())
            return;
          navigate(target);
          if (target == "Settings" &&
              manager->property("compactSections").toBool())
            QTimer::singleShot(0, manager, [this] {
              if (page != "Settings" || !manager || !manager->isVisible())
                return;
              for (auto b : manager->findChildren<QPushButton *>())
                if (b->property("key") == "nav-Settings" && b->menu())
                  b->menu()->popup(b->mapToGlobal(QPoint(0, b->height())));
            });
        });
    jump->setProperty("compactNav", slim);
    stamp(jump, "nav-" + target);
    nav->addWidget(jump);
    if (target != "Settings" || page != target)
      continue;
    settingsButton = jump;
    if (collapsed)
      continue;
    auto links = frame();
    auto list = column(links, 0, 2);
    list->setContentsMargins(px(10), 0, 0, 0);
    const QStringList names{"General", "Release channels\nand installations",
                            "Downloads and\nverification"};
    for (int n = 0; n < sections.size(); ++n) {
      auto link = button(names[n], "", "section", sections[n], [this, n] {
        if (auto sc = manager->findChild<QScrollArea *>())
          jumpTo(sc, n);
      });
      stamp(link, "settings-section-" + QString::number(n));
      link->setCheckable(true);
      link->setAutoExclusive(true);
      link->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Fixed);
      shortcuts.append(link);
      list->addWidget(link);
    }
    nav->addWidget(links);
    if (manager->property("expandSections").toBool() && !portalReducedMotion &&
        allowsMotion(*manager)) {
      auto expand = new QPropertyAnimation(links, "maximumHeight", links);
      expand->setStartValue(0);
      expand->setEndValue(links->sizeHint().height());
      expand->setDuration(145);
      expand->setEasingCurve(QEasingCurve::OutCubic);
      connect(expand, &QPropertyAnimation::finished, links,
              [links] { links->setMaximumHeight(QWIDGETSIZE_MAX); });
      expand->start(QAbstractAnimation::DeleteWhenStopped);
    }
  }
  manager->setProperty("expandSections", false);
  manager->setProperty("compactSections", collapsed);
  nav->addStretch();
  if (!slim) {
    nav->addWidget(label(val(state, "status", "Starting…"), "small", true));
    nav->addWidget(label("Verity " + val(state, "version"), "small"));
  }
  auto quit = button(slim ? "" : "Quit Verity", "power", "nav", "Quit Verity",
                     [this] { requestQuit(); });
  quit->setProperty("compactNav", slim);
  nav->addWidget(quit);
  root->addWidget(side);
  auto main = column(nullptr, small ? 8 : slim ? 13 : 20, small ? 8 : 13);
  auto head = line(nullptr, 0, 8);
  QString caption =
      page == "Settings"
          ? "Release checks, desktop behaviour and installation sources"
      : page == "History" ? "Activity on this device"
      : page == "About"   ? "Verified. Current. Connected."
                          : distance(state.value("last").toInteger());
  if (page == "Applications" &&
      (state.value("checking").toBool() || state.value("stale").toBool()))
    caption = val(state, "status") + " · " + caption;
  if (page == "Applications" && state.value("rateLimited").toBool())
    caption = "GitHub reset · " + when(state.value("retry").toInteger());
  if (page == "Applications" && state.value("paused").toBool())
    caption = pauseLabel(state.value("pauseAll").toInteger());
  settingsHint = nullptr;
  if (page == "Settings") {
    auto title = frame();
    auto box = column(title, 0, 3);
    box->addWidget(label(page, "title", true));
    settingsHint = new QStackedLayout;
    settingsHint->addWidget(label(caption, "small", true));
    auto saved = label(savedText, "small", true);
    stamp(saved, "settings-feedback");
    saved->setStyleSheet("color: " + colors().good);
    settingsHint->addWidget(saved);
    settingsHint->setCurrentIndex(savedTimer.isActive() ? 1 : 0);
    box->addLayout(settingsHint);
    head->addWidget(title, 1);
  } else {
    head->addWidget(
        pair(page == "History" ? "Update history" : page, caption, "title"), 1);
  }
  auto busy = working || state.value("checking").toBool() ||
              state.value("rateLimited").toBool() || state.isEmpty();
  if (page == "Applications") {
    auto refresh = button(small                              ? ""
                          : state.value("checking").toBool() ? "Checking…"
                                                             : "Check now",
                          "refresh", small ? "icon" : "", "Check now",
                          [this] { command("check"); });
    refresh->setEnabled(!busy);
    stamp(refresh, "check");
    head->addWidget(refresh);
    if (state.value("eligible").toInt() > 0) {
      auto update = button(small ? "" : "Update all", "download", "primary",
                           "Review all eligible updates",
                           [this] { command("review", "all"); });
      update->setEnabled(!busy);
      stamp(update, "batch");
      head->addWidget(update);
    }
  }
  if (page == "History") {
    auto backups = button(small ? "" : "Backups", "folder", small ? "icon" : "",
                          "Uninstall backups", [this] { command("backups"); });
    backups->setEnabled(!working);
    head->addWidget(backups);
  }
  if (page == "History" && !state.value("history").toArray().isEmpty())
    head->addWidget(button(
        small ? "Clear" : "Clear history", "", "", "Clear history", [this] {
          ask("Clear history?",
              "This removes the activity list on this device. Installed files "
              "and "
              "backups stay in place.",
              "Clear history", [this] { command("clearHistory"); });
        }));
  if (isSpectrum()) {
    auto header = column(nullptr, 0, small ? 5 : 8);
    header->addLayout(head);
    header->addWidget(frame("spectrumRule"));
    main->addLayout(header);
  } else {
    main->addLayout(head);
  }
  if (page == "Applications" && state["unreadFailures"].toInt())
    main->addWidget(failureLink());
  if (!notice.isEmpty() || !warningText().isEmpty())
    main->addWidget(banner());
  auto contents = page == "Applications" ? applications()
                  : page == "Settings"   ? settings()
                  : page == "History"    ? history()
                                         : about();
  auto sc = scroll(contents);
  sc->setAccessibleName(page);
  if (settingsButton && collapsed) {
    auto menu = new QMenu(settingsButton);
    menu->setAccessibleName("Settings sections");
    for (int n = 0; n < sections.size(); ++n)
      menu->addAction(sections[n], sc, [sc, n] { jumpTo(sc, n); });
    settingsButton->setMenu(menu);
  } else if (!shortcuts.isEmpty()) {
    const auto mark = [sc, shortcuts] {
      auto bar = sc->verticalScrollBar();
      const auto boxes = settingGroups(sc);
      int active = 0;
      for (int i = 1; i < boxes.size(); ++i)
        if (boxes[i]->y() <= bar->value() + 2 ||
            (bar->maximum() > 0 && bar->value() == bar->maximum()))
          active = i;
      // Collapsed sections can share the same final scroll position. Keep
      // the section that was actually selected while its focus is visible.
      if (auto focus = sc->window()->focusWidget()) {
        for (int i = 0; i < boxes.size(); ++i) {
          if (boxes[i]->isAncestorOf(focus) &&
              sc->viewport()->rect().intersects(QRect(
                  focus->mapTo(sc->viewport(), QPoint()), focus->size()))) {
            active = i;
            break;
          }
        }
      }
      if (auto current = shortcuts.value(active))
        current->setChecked(true);
    };
    connect(sc->verticalScrollBar(), &QScrollBar::valueChanged, body, mark);
    connect(sc->verticalScrollBar(), &QScrollBar::rangeChanged, body, mark);
    connect(qApp, &QApplication::focusChanged, body,
            [sc, mark](QWidget *, QWidget *next) {
              if (next && sc->isAncestorOf(next))
                mark();
            });
    QTimer::singleShot(0, body, mark);
  }
  main->addWidget(sc, 1);
  if (page == "Applications") {
    auto footer = line(nullptr, 0, 6);
    footer->addWidget(symbol("shield", 15, colors().secondary));
    int ready = state.value("eligible").toInt();
    const int separate = state.value("pending").toInt() - ready;
    QStringList counts;
    if (ready)
      counts << QString("%1 ready to update").arg(ready);
    if (separate)
      counts << QString("%1 %2 separate review")
                    .arg(separate)
                    .arg(separate == 1 ? "needs" : "need");
    auto summary = counts.isEmpty() ? QString("Updates require your approval")
                                    : counts.join(" · ");
    if (!QSystemTrayIcon::isSystemTrayAvailable())
      summary =
          state["appImage"].toBool() && !state["menuInstalled"].toBool()
              ? "No tray · Reopen the AppImage or add a shortcut in Settings"
              : "Tray unavailable · Reopen Verity from the launcher";
    footer->addWidget(label(summary, "small", true), 1);
    footer->addWidget(button("Rescan", "folder", "quiet",
                             "Rescan local installations",
                             [this] { command("rescan"); }));
    main->addLayout(footer);
  }
  root->addLayout(main, 1);
  return body;
}
QWidget *Shell::applications() {
  auto content = frame();
  auto root = column(content, 0, 14);
  auto stats = line(nullptr, 0, small ? 5 : 9);
  stats->addWidget(stat("Installed", state.value("installed").toInt(), "cube",
                        "large", colors().secondary, small),
                   1);
  stats->addWidget(stat("Updates", state.value("pending").toInt(), "up", "v",
                        updateOrange(), small),
                   1);
  stats->addWidget(stat("Up to date", state.value("current").toInt(),
                        "checkcircle", "positive", colors().good, small),
                   1);
  root->addLayout(stats);
  auto bar = line(nullptr, 0, 3);
  bar->addWidget(label(small ? "Apps" : "iruixos applications", "h", true), 1);
  const bool duplicates = !state["copyGroups"].toArray().isEmpty();
  if (duplicates) {
    auto compare =
        button(slim ? "" : "Compare copies", "folder", slim ? "icon" : "quiet",
               "Compare copies", [this] { compareCopies(); });
    stamp(compare, "compare-copies");
    bar->addWidget(compare);
  }
  for (auto f : QStringList{"All", "Updates", "Current"}) {
    auto btn = button(f, "", f == filter ? "active" : "filter", f, [this, f] {
      filter = f;
      manager->setProperty("resetScroll", true);
      refreshViews();
    });
    btn->setCheckable(true);
    btn->setChecked(f == filter);
    stamp(btn, "filter-" + f);
    bar->addWidget(btn);
  }
  root->addLayout(bar);
  auto box = frame("card");
  auto apps = applicationGrid(false, slim);
  if (small)
    apps->setHorizontalSpacing(px(5));
  apps->setContentsMargins(px(small ? 7 : 13), px(1), px(small ? 6 : 10),
                           px(1));
  box->setLayout(apps);
  int count = 0;
  for (auto item : state.value("rows").toArray()) {
    auto row = item.toObject();
    if ((filter == "Updates" && !row["pending"].toBool()) ||
        (filter == "Current" && !row["current"].toBool()))
      continue;
    appendApplication(apps, count++, row, false);
  }
  if (count)
    root->addWidget(box);
  else {
    delete box;
    if (state.isEmpty())
      empty(root, "Looking for applications",
            "Reading known installation locations…");
    else
      empty(root, "No matching applications",
            "Select All to review other versions and installation options.");
  }
  root->addStretch();
  return content;
}
QWidget *Shell::settings() {
  auto content = frame();
  auto root = column(content, 0, 12);
  auto s = state.value("settings").toObject();
  if (s.isEmpty()) {
    empty(root, "Reading preferences", "Verity will be ready shortly.");
    return content;
  }
  auto group = [root](QString title) {
    auto box = frame("card");
    auto body = column(box, 1, 0);
    auto header = line(nullptr, 11);
    box->setProperty("sectionTitle", title);
    auto heading = label(title, "h", true);
    heading->setFocusPolicy(Qt::ClickFocus);
    stamp(heading, "section-title-" + title);
    header->addWidget(heading);
    body->addLayout(header);
    root->addWidget(box);
    return body;
  };
  auto general = group(sections[0]);
  auto entry = [](QVBoxLayout *section, QWidget *row) {
    section->addWidget(divider());
    section->addWidget(row);
  };
  auto toggle = [&](QString key, QString title, QString details) {
    auto sw = new Switch(title, s[key].toBool(),
                         [this, key](bool v) { setting(key, v); });
    entry(general, settingRow(title, details, sw));
  };
  QList<int> periods{0, 15, 30, 60, 120, 240, 360, 720, 1440};
  const int selected = s["interval"].toInt();
  if (!periods.contains(selected))
    periods.append(selected);
  QStringList times;
  for (auto v : periods)
    times << (!v          ? "Manual only"
              : v == 1440 ? "Daily"
                          : QString("%1 minutes").arg(v));
  entry(general,
        settingRow("Check interval",
                   "Default for apps with separate settings. Checks never "
                   "install software.",
                   combo("Check interval", times, periods.indexOf(selected),
                         [this, periods](int i) {
                           setting("interval", periods.at(i));
                         })));
  auto allPause = pauseLabel(state.value("pauseAll").toInteger());
  entry(general,
        settingRow("Pause all checks",
                   allPause.isEmpty() ? "Skip scheduled checks and reminders. "
                                        "Individual pauses are kept."
                                      : allPause,
                   pauseControl()));
  if (state["appImage"].toBool()) {
    const bool added = state["menuInstalled"].toBool();
    entry(general,
          settingRow(
              "Application menu",
              added
                  ? "Opens this AppImage. Remove the shortcut before moving it."
                  : "Add a shortcut for this AppImage, even on desktops "
                    "without a tray.",
              button(added ? "Remove…" : "Add…", "cube", "",
                     added ? "Remove Verity shortcut" : "Add Verity shortcut",
                     [this, added] { reviewShortcut(!added); })));
  }
  const auto login = val(state, "loginNotice");
  if (state.value("loginReview").isObject()) {
    auto review = button("Review…", "", "", "Review start at login",
                         [this] { reviewLogin(); });
    review->setEnabled(!working);
    entry(general, settingRow("Start at login", login, review));
  } else {
    toggle("startup", "Start at login",
           login.isEmpty() ? "Run in the background after signing in." : login);
  }
  toggle("notifications", "Update notifications",
         "Notify once for each new available version.");
  toggle("close_to_tray", "Keep running when closed",
         "Continue monitoring when the manager closes.");
  const QStringList themes{"System", "Light", "Dark", "Spectrum"};
  entry(general,
        settingRow(
            "Appearance", "Follow the desktop or choose a theme.",
            combo("Appearance", themes, themes.indexOf(val(s, "theme")),
                  [this, themes](int i) { setting("theme", themes.at(i)); })));
  if (isSpectrum()) {
    QStringList names;
    for (const auto &accent : spectrumAccents())
      names.append(accent.name);
    auto accents = combo(
        "Spectrum accent", names,
        names.indexOf(val(s, "spectrum_accent", "Purple")),
        [this, names](int i) { setting("spectrum_accent", names.at(i)); });
    const int size = px(14);
    accents->setIconSize({size, size});
    for (int i = 0; i < names.size(); ++i) {
      QPixmap dot(64, 64);
      dot.fill(Qt::transparent);
      QPainter painter(&dot);
      painter.setRenderHint(QPainter::Antialiasing);
      // Keep the selected dot visible against its own highlight colour.
      painter.setPen(QPen(QColor(colors().canvas), 5));
      painter.setBrush(QColor(spectrumAccents().at(i).swatch));
      painter.drawEllipse(QRectF(5, 5, 54, 54));
      painter.end();
      accents->setItemIcon(i, QIcon(dot));
    }
    entry(general,
          settingRow("Spectrum accent",
                     "Highlight selections and switches in Verity.", accents));
  }
  auto scale = [&](const QString &key, const QString &title,
                   const QString &detail) {
    const QStringList levels{"100%", "125%", "150%", "175%", "200%"};
    entry(general,
          settingRow(title, detail,
                     combo(title, levels, (s[key].toInt(100) - 100) / 25,
                           [this, key](int index) {
                             setting(key, 100 + 25 * index);
                           })));
  };
  scale("tray_scale", "Tray window scale", "Size of the compact panel.");
  scale("manager_scale", "Main window scale",
        "Size of the manager and its dialogs.");
  const QStringList formats{"System", "12-hour", "24-hour"};
  entry(general,
        settingRow("Time format",
                   "Use the desktop clock format or choose your own.",
                   combo("Time format", formats,
                         formats.indexOf(val(s, "time_format", "System")),
                         [this, formats](int index) {
                           setting("time_format", formats.at(index));
                         })));
  auto releases = group(sections[1]);
  for (auto item : state.value("apps").toArray()) {
    QString app = item.toString();
    auto container = frame();
    auto block = column(container, 0, 0);
    auto header = line(nullptr, 0, 10);
    header->setContentsMargins(px(2), px(2), px(11), px(2));
    auto heading = frame();
    auto row = line(heading, 0, 10);
    auto mark = art(app.toLower(), small ? 22 : 30);
    stamp(mark, "settings-icon-" + app);
    row->addWidget(mark);
    auto details = frame();
    auto channels = column(details, 0, 0);
    entry(releases, container);
    auto pref = s["apps"].toObject()[app].toObject();
    bool pre = pref["previews"].toBool();
    auto channel =
        combo(app + " release channel", {"Stable", "Pre-release"}, pre ? 1 : 0,
              [this, app](int i) { setting("previews", i == 1, app); });
    channel->setAccessibleDescription(
        pre ? "Includes published previews and stable releases."
            : "Stable releases only.");
    auto policy = state.value("links").toObject()[app].toObject();
    bool linked = policy["linked"].toBool();
    bool broken = state.value("syncErrors").toArray().contains(app);
    auto description = pauseLabel(policy["pause_until"].toInteger());
    if (description.isEmpty() && state.value("paused").toBool())
      description = "Global pause applies.";
    QStringList summary;
    if (broken)
      summary << "Sync error";
    if (!description.isEmpty())
      summary << description;
    else if (linked && !broken)
      summary << "Synced checks";
    if (summary.isEmpty())
      summary << "Checks and options";
    auto caption = summary.join(" · ");
    row->addWidget(pair(app, caption), 1);
    header->addWidget(disclosure(heading, details, "checks-" + app,
                                 app + " checks and options", caption,
                                 expandedChecks.contains(app),
                                 [this, app](bool open) {
                                   if (open)
                                     expandedChecks.insert(app);
                                   else
                                     expandedChecks.remove(app);
                                 }),
                      1);
    header->addWidget(channel);
    block->addLayout(header);
    block->addWidget(details);
    auto options = line(nullptr, 0, 4);
    options->setContentsMargins(px(10), 0, px(10), px(9));
    entry(channels,
          settingRow(app + " checks",
                     !description.isEmpty() ? description
                                            : "Follow the saved schedule.",
                     pauseControl(app)));
    for (auto item : state["copyGroups"].toArray()) {
      const auto group = item.toObject();
      if (val(group, "app") != app)
        continue;
      entry(channels,
            settingRow(app + " installations",
                       group["missing"].toBool() ? "The chosen copy is missing."
                       : group["selected"].toBool()
                           ? "Tracking one copy."
                           : QString("Tracking all %1 copies.")
                                 .arg(group["copies"].toArray().size()),
                       button("Compare…", "folder", "quiet",
                              "Compare " + app + " copies",
                              [this, app] { compareCopies(app); })));
    }
    auto manual = val(pref, "manual");
    if (app != "Verity") {
      auto sync = button(
          broken   ? "Sync error"
          : linked ? "Unlink settings"
                   : "Link settings…",
          "", "quiet",
          (linked ? "Unlink " : "Link ") + app + " update settings",
          [this, app, linked] {
            auto schedule = state["settings"].toObject()["interval"].toInt();
            auto hours = (schedule == 60 || schedule == 360 ||
                          schedule == 720 || schedule == 1440)
                             ? schedule / 60
                             : 6;
            auto rate = !schedule ? QString("manual checks only")
                                  : QString("checks every %1 hour%2")
                                        .arg(hours)
                                        .arg(hours == 1 ? "" : "s");
            auto channel = state["settings"]
                                   .toObject()["apps"]
                                   .toObject()[app]
                                   .toObject()["previews"]
                                   .toBool()
                               ? "stable and preview releases"
                               : "stable releases only";
            ask((linked ? "Unlink " : "Link ") + app + "?",
                linked
                    ? QString("Each app will use its own saved schedule and "
                              "channel. Version holds stay in Verity.")
                    : QString("Start with %1 and %2. Verity will run scheduled "
                              "checks. Change these choices here or in "
                              "%3.\n\nApplies to all compatible AppImages of "
                              "this app. Older builds keep their own checks.")
                          .arg(channel, rate, app),
                linked ? "Unlink" : "Link settings",
                [this, app, linked] { setting("link", !linked, app); });
          });
      sync->setEnabled(!broken);
      options->addWidget(sync);
      if (linked) {
        QList<int> hours{-1, 0, 1, 6, 12, 24};
        int selected =
            policy["automatic"].toBool() ? policy["interval"].toInt() : -1;
        entry(channels,
              settingRow("Synced with " + app,
                         selected < 0 ? "Only check when you ask."
                         : selected == 0
                             ? "Check when Verity starts."
                             : "Verity checks at startup and on this schedule.",
                         combo(
                             app + " shared schedule",
                             {"Manual only", "Startup only", "Every hour",
                              "Every 6 hours", "Every 12 hours", "Daily"},
                             hours.indexOf(selected),
                             [this, app, hours](int i) {
                               setting("sharedSchedule", hours.at(i), app);
                             })));
      }
      auto caption =
          "Locate " + app +
          (app == "DiskLens" ? " AppImage or native binary" : " AppImage");
      auto path = button(
          manual.isEmpty() ? "Locate…" : "Change path…", "folder", "quiet",
          caption, [this, app, caption] {
            QString path = QFileDialog::getOpenFileName(
                manager, caption, QDir::homePath(),
                app == "DiskLens"
                    ? "AppImages and DiskLens (*.AppImage *.appimage disklens "
                      "DiskLens-*-linux-x86_64);;All files (*)"
                    : "AppImages (*.AppImage *.appimage);;All files (*)");
            if (!path.isEmpty())
              setting("manual", path, app);
          });
      options->addWidget(path);
      if (!manual.isEmpty())
        options->addWidget(button("Clear", "", "quiet",
                                  "Clear manual location for " + app,
                                  [this, app] { setting("manual", "", app); }));
    }
    if (slim && options->count()) {
      options->addStretch();
      channels->addLayout(options);
      options = line(nullptr, 0, 4);
      options->setContentsMargins(px(10), 0, px(10), px(9));
    }
    options->addStretch();
    bool snoozed =
        pref["snooze_until"].toInteger() > QDateTime::currentSecsSinceEpoch();
    bool ignored = !val(pref, "ignored").isEmpty();
    auto snooze =
        button(snoozed ? "Unsnooze" : "Snooze 24 h", "clock", "quiet",
               snoozed ? "Resume " + app : "Snooze " + app + " for 24 hours",
               [this, app, snoozed] { setting("snooze", !snoozed, app); });
    options->addWidget(snooze);
    bool pending = false;
    for (auto v : state.value("rows").toArray())
      if (v.toObject()["app"].toString() == app &&
          v.toObject()["pending"].toBool())
        pending = true;
    if (ignored || pending) {
      options->addWidget(
          button(ignored ? "Stop ignoring" : "Ignore version", "", "quiet",
                 ignored ? "Restore " + app + " release"
                         : "Ignore this " + app + " version",
                 [this, app, ignored] { setting("ignore", !ignored, app); }));
    }
    channels->addLayout(options);
    if (!manual.isEmpty()) {
      auto path = label(manual, "small", true);
      path->setContentsMargins(px(12), 0, px(12), px(8));
      channels->addWidget(path);
    }
  }
  auto downloads = group(sections[2]);
  entry(downloads,
        settingRow("Release cache",
                   "Keep the most recent GitHub results available offline.",
                   button("Open folder", "folder", "", "Open cache folder",
                          [this] { command("openCache"); })));
  entry(downloads,
        settingRow(
            "Clear cached releases",
            "Keeps settings, signed build identities, backups and history.",
            button("Clear cache", "", "", "Clear cache",
                   [this] { command("clearCache"); })));
  entry(downloads, settingRow("Publisher signatures and SHA-256",
                              "Required for in-app installation. Downloads are "
                              "staged privately on the destination filesystem.",
                              symbol("shield", 22, colors().good)));
  root->addStretch();
  return content;
}
QWidget *Shell::history() {
  auto content = frame();
  auto root = column(content, 0, 6);
  if (state.value("history").toArray().isEmpty())
    empty(root, "No activity yet",
          "Installations, updates, uninstalls and restores will appear here.");
  auto next = state.value("historySequence").toInteger();
  for (auto v : state.value("history").toArray()) {
    const auto id = next--;
    auto item = v.toObject();
    auto w = frame("card");
    auto l = column(w, 2, 0);
    auto heading = frame();
    auto header = line(heading, 0, 10);
    auto summary = column(nullptr, 0, 3);
    auto title = line(nullptr, 0, 8);
    QString app = val(item, "app");
    auto outcome = val(item, "outcome");
    const bool unread = item["needs_review"].toBool();
    header->addWidget(art(app.toLower(), small ? 22 : 28));
    title->addWidget(label(app, "h"));
    if (unread)
      title->addWidget(symbol("warn", 15, colors().warn));
    title->addWidget(label(
        outcome, outcome == "Failed"                              ? "bad"
                 : outcome == "Cancelled" || outcome == "Skipped" ? "warning"
                                                                  : "good"));
    title->addStretch();
    const auto timestamp = when(item["at"].toInteger());
    auto time = label(timestamp, "small", small);
    if (!small)
      title->addWidget(time);
    summary->addLayout(title);
    const auto transition = val(item, "before") + " → " + val(item, "target") +
                            " · " + val(item, "method");
    summary->addWidget(label(transition, "small", true));
    if (small)
      summary->addWidget(time);
    header->addLayout(summary, 1);
    auto details = frame();
    // Do not build hundreds of hidden selectable path and message widgets.
    auto populate = [item, details, outcome] {
      if (details->layout())
        return;
      auto body = column(details, 9, 6);
      body->addWidget(divider());
      if (!val(item, "observed").isEmpty())
        body->addWidget(
            label("Detected " + val(item, "observed") +
                      (outcome == "Removed"       ? " on the retained copy"
                       : outcome == "Uninstalled" ? " after uninstall"
                       : outcome == "Restored"    ? " after restore"
                                                  : " after installation"),
                  "meta", true));
      for (QString key : {"integrity", "instance", "message"})
        if (!val(item, key).isEmpty())
          body->addWidget(selectable(val(item, key), "small"));
    };
    const bool expanded = expandedHistory.contains(id);
    if (expanded)
      populate();
    l->addWidget(
        disclosure(heading, details, "history-" + QString::number(id),
                   app + " · " + outcome + " · " + timestamp,
                   (unread ? "Needs review. " : "") + transition, expanded,
                   [this, id, unread, populate](bool open) {
                     if (open) {
                       expandedHistory.insert(id);
                       populate();
                       if (unread)
                         send({{"cmd", "acknowledgeFailure"}, {"id", id}});
                     } else
                       expandedHistory.remove(id);
                   }));
    l->addWidget(details);
    root->addWidget(w);
  }
  root->addStretch();
  return content;
}
QWidget *Shell::about() {
  auto content = frame();
  auto root = column(content, 0, 12);
  auto intro = frame("summary");
  auto header = column(intro, small ? 10 : 16, 8);
  auto top = line(nullptr, 0, 14);
  top->addWidget(art("verity", small ? 42 : 68));
  top->addWidget(
      pair("Verity", "Version " + val(state, "version"), "brandLarge"), 1);
  auto credit = new BrandCredit;
  credit->setReducedMotion(portalReducedMotion);
  stamp(credit, "website");
  header->addLayout(top);
  if (small)
    header->addWidget(credit, 0, Qt::AlignLeft);
  else
    top->addWidget(credit);
  connect(credit, &QAbstractButton::clicked, this,
          [this] { command("website"); });
  root->addWidget(intro);
  root->addWidget(label(
      "A tray-first release monitor and installer for iruixos applications.",
      "h", true));
  root->addWidget(label(val(state, "platform") + " · Qt " + qVersion() + " · " +
                            qApp->platformName(),
                        "meta", true));
  root->addWidget(
      label("Verity checks public GitHub releases. All installation actions "
            "need your approval. Settings, trusted build records and history "
            "stay on this device.",
            "meta", true));
  auto links = frame("card");
  auto items = column(links, 1);
  for (auto item : state.value("apps").toArray()) {
    auto app = item.toString();
    if (items->count())
      items->addWidget(divider());
    auto row = line(nullptr, 8, 8);
    row->addWidget(art(app.toLower(), 24));
    row->addWidget(label("iruixos/" + app, "strong", true), 1);
    auto b = button("Releases", "external", "quiet",
                    "Open " + app + " releases on GitHub",
                    [this, app] { send({{"cmd", "release"}, {"app", app}}); });
    row->addWidget(b);
    items->addLayout(row);
  }
  root->addWidget(links);
  auto legal = line(nullptr, 0, 6);
  legal->addWidget(label("© 2026 iruixos", "strong", true), 1);
  legal->addWidget(
      button(small ? "" : "MIT License", "info", small ? "icon" : "quiet",
             "Read the MIT License",
             [this] { readDocument("MIT License", ":/LICENSE"); }));
  legal->addWidget(
      button(small ? "" : "What’s new", "history", small ? "icon" : "quiet",
             "Read the changelog",
             [this] { readDocument("What’s new", ":/CHANGELOG.md"); }));
  root->addLayout(legal);
  root->addWidget(
      label("Built with Rust, CXX-Qt and Qt 6. The distribution includes the "
            "license and third-party notices. Verified AppImage updates close "
            "and reopen Verity with your approval.",
            "small", true));
  root->addStretch();
  return content;
}
