// This translation unit is absent from production builds.
#include "brandcredit.hpp"
#include "shell.h"
#include <QAbstractItemView>
#include <QAccessible>
#include <QCheckBox>
#include <QComboBox>
#include <QDateTime>
#include <QDir>
#include <QFile>
#include <QHelpEvent>
#include <QJsonDocument>
#include <QMap>
#include <QPainter>
#include <QPlainTextEdit>
#include <QProcess>
#include <QSaveFile>
#include <QScreen>
#include <QScrollBar>
#include <QTest>
#include <QTextEdit>
#include <sys/file.h>
#include <tuple>

namespace {
void require(bool ok, const QString &what) {
  if (!ok)
    qFatal("UI check failed: %s", qPrintable(what));
}
void waitFor(std::function<bool()> f, const char *name, int limit = 8000) {
  require(QTest::qWaitFor(f, limit), name);
  QTest::qWait(24);
}
QAbstractButton *find(QWidget *w, const QString &name) {
  if (!w)
    return nullptr;
  for (auto b : w->findChildren<QAbstractButton *>()) {
    if (b->isVisible() &&
        (b->accessibleName() == name || b->property("key") == name))
      return b;
  }
  return nullptr;
}
void click(QWidget *w, const QString &name) {
  auto b = find(w, name);
  require(b && b->isEnabled(), "Missing or disabled " + name);
  if (auto sc = w->findChild<QScrollArea *>(); sc && sc->isAncestorOf(b))
    sc->ensureWidgetVisible(b);
  b->setFocus(Qt::TabFocusReason);
  QTest::keyClick(b, Qt::Key_Space);
  QTest::qWait(55);
}
// Compare the actual logical geometry after the native layout and CSS have
// settled. In particular, Verity has no launch button and pending releases
// can have long version labels. Neither may shift a neighbouring column.
void checkGeometry(QWidget *window, const QString &screen) {
  for (auto text : window->findChildren<QTextEdit *>()) {
    if (text->isVisible() && text->property("pathText").toBool())
      require(!text->horizontalScrollBar()->maximum() &&
                  !text->verticalScrollBar()->maximum(),
              screen + " clipped " + text->accessibleName());
  }
  for (auto sc : window->findChildren<QScrollArea *>()) {
    if (sc->isVisible())
      require(sc->horizontalScrollBar()->maximum() == 0,
              screen + " overflows horizontally in " + sc->accessibleName());
  }
  for (auto grid : window->findChildren<QGridLayout *>()) {
    if (!grid->parentWidget() || !grid->parentWidget()->isVisible() ||
        !grid->objectName().endsWith("Rows"))
      continue;
    QMap<QString, int> anchors;
    auto aligned = [&](const QString &what, int x) {
      if (!anchors.contains(what))
        anchors[what] = x;
      require(anchors[what] == x,
              screen + " misaligned " + what +
                  QString(" at %1, expected %2").arg(x).arg(anchors[what]));
    };
    int count = 0;
    for (int row = 1; row < grid->rowCount(); row += 6) {
      auto cell = [&](int column, int offset = 0) -> QWidget * {
        auto item = grid->itemAtPosition(row + offset, column);
        return item ? item->widget() : nullptr;
      };
      auto icon = cell(0), title = cell(1), method = cell(1, 2);
      auto version = cell(2), status = cell(3), action = cell(4),
           launch = cell(5);
      require(icon && title && method && action, screen + " missing row cells");
      count++;
      aligned("icon", icon->x());
      aligned("app name", title->x());
      aligned("method", method->x());
      aligned("action edge", action->geometry().right());
      if (launch)
        aligned("launch", launch->x());
      if (action->property("key").toString().startsWith("action-"))
        aligned("review and install", action->x());
      const int center = icon->geometry().center().y();
      for (auto w : {action, launch, status}) {
        if (w)
          require(qAbs(w->geometry().center().y() - center) <= 1,
                  screen + " off-centre action or status");
      }
      require(method->y() > title->geometry().bottom(),
              screen + " overlaps subtitle");
      if (version) {
        auto channel = cell(2, 2);
        require(status && channel, screen + " missing release cells");
        aligned("version", version->x());
        aligned("channel", channel->x());
        aligned("status", status->x());
        require(version->x() == channel->x() && method->y() == channel->y(),
                screen + " metadata column or baseline");
        int firstLine = version->contentsRect().top() + version->y() +
                        (version->fontMetrics().height() - 1) / 2;
        require(qAbs(title->geometry().center().y() - firstLine) <= 1,
                screen + " name/version baseline");
        require(version->geometry().right() < status->x() &&
                    status->geometry().right() < action->x(),
                screen + " overlapping columns");
      }
    }
    if (count)
      qInfo().noquote() << "Aligned rows" << screen << count << anchors;
  }
  if (screen == "settings" || screen == "linked-settings") {
    QRect first;
    for (auto combo : window->findChildren<QComboBox *>()) {
      if (!combo->isVisible())
        continue;
      QRect rect(combo->mapTo(window, QPoint()), combo->size());
      if (first.isNull())
        first = rect;
      require(first.left() == rect.left() && first.right() == rect.right(),
              screen + " settings fields");
    }
  }
}

void capture(QWidget *w, const QString &name) {
  require(w && w->isVisible(), name + " isn't visible");
  QTest::qWait(45);
  auto path =
      QDir(qEnvironmentVariable("VERITY_UI_CAPTURE")).filePath(name + ".png");
  require(w->grab().save(path), "Could not write " + name);
  checkGeometry(w, name);
  qInfo().noquote() << name << w->size();
  for (auto b : w->findChildren<QAbstractButton *>()) {
    if (b->isVisible() && b->isEnabled() && b->focusPolicy() != Qt::NoFocus) {
      require(!b->accessibleName().isEmpty() || !b->text().isEmpty(),
              "Control has no accessible name");
    }
  }
}
void escape(QWidget *w) {
  QTest::keyClick(w, Qt::Key_Escape);
  QTest::qWait(60);
}
} // namespace

static void runTransaction(Shell *s, bool batch) {
  using ui::val;
  require(QDir::homePath().startsWith("/tmp/verity-ui-") &&
              qApp->platformName() == "offscreen",
          "isolated transaction");
  require(s->state["eligible"].toInt() == (batch ? 2 : 0),
          "no non-fixture updates");
  auto rows = s->state["rows"].toArray();
  QJsonObject link;
  for (auto item : rows) {
    auto r = item.toObject();
    if (val(r, "app") == "LinkWatch") {
      if (batch)
        require(
            val(r, "location").startsWith(QDir::homePath() + "/Applications/"),
            "temporary instance");
      else
        require(!r["installed"].toBool(), "missing app");
      link = r;
    }
  }
  require(!link.isEmpty(), "LinkWatch row");
  for (int attempt = 0; attempt < 2; attempt++) {
    bool retry = attempt == 1;
    auto parent = retry ? s->manager : s->compact;
    auto key = batch ? QString("batch") : "action-" + val(link, "id");
    click(parent, key);
    waitFor([&] { return !s->popup.isNull(); }, "transaction review");
    auto review = s->popup;
    if (batch) {
      auto proceed = review->findChild<QCheckBox *>();
      require(proceed && proceed->isVisible() && !proceed->isChecked(),
              "default stop policy");
      if (retry)
        QTest::mouseClick(proceed, Qt::LeftButton);
      require(proceed->isChecked() == retry, "continue choice");
    } else {
      if (auto approve = find(review, "Confirm installation");
          approve && !approve->isEnabled())
        click(review, "edition-x86_64");
    }
    capture(review, retry ? "second-review" : "initial-review");
    click(review, batch ? "Confirm update" : "Confirm installation");
    if (!retry && !batch) {
      s->requestQuit();
      require(s->stopPrompt, "quit during a transfer needs confirmation");
      s->stopPrompt->reject();
      require(!s->quitting && s->working, "cancel quit keeps transfer active");
      waitFor(
          [&] {
            return !s->working ||
                   (s->stage && s->stage->text().contains("Downloading"));
          },
          "download", 65000);
      require(
          s->working,
          "stopped before download: " +
              val(s->state["history"].toArray().at(0).toObject(), "message"));
      capture(s->popup, "download");
      click(s->popup, "Cancel before installation");
    }
    waitFor([&] { return !s->working && s->popup && find(s->popup, "Done"); },
            "transaction result", 160000);
    capture(s->popup, retry ? "second-result" : "initial-result");
    auto history = s->state["history"].toArray();
    require(history.size() == (batch ? 2 : 1) * (attempt + 1),
            "one record per item");
    for (int i = 0; i < (batch ? 2 : 1); ++i)
      qInfo().noquote() << val(history.at(i).toObject(), "outcome")
                        << val(history.at(i).toObject(), "message");
    auto latest = val(history.first().toObject(), "outcome");
    require(latest == (batch ? (retry ? "Updated" : "Skipped")
                             : (retry ? "Installed" : "Cancelled")),
            "transaction outcome");
    if (batch)
      require(val(history.at(1).toObject(), "outcome") == "Failed",
              "locked instance rejected");
    if (retry)
      require(find(s->popup, "Launch LinkWatch"),
              "launch offered after re-detection");
    click(s->popup, "Done");
    if (!retry)
      click(s->compact, "manager");
  }
  click(s->manager, "nav-History");
  capture(s->manager, "transaction-history");
  require(find(s->manager, "nav-History") &&
              find(s->manager, "nav-History")->hasFocus(),
          "history opens with the correct navigation focus");
  click(s->manager, "Quit Verity");
  click(s->popup, "Quit");
}

static void runMigration(Shell *s) {
  using ui::val;
  require(QDir::homePath().startsWith("/tmp/verity-ui-") &&
              qApp->platformName() == "offscreen",
          "isolated migration");
  QString key;
  for (auto v : s->state["rows"].toArray()) {
    auto row = v.toObject();
    if (val(row, "app") == "LinkWatch" &&
        val(row, "location") ==
            QDir::homePath() + "/Applications/LinkWatch.AppImage")
      key = "details-" + val(row, "id");
  }
  require(!key.isEmpty(), "migration fixture");
  click(s->compact, "manager");
  auto options = [&] {
    click(s->manager, key);
    click(s->popup, "Installation options for LinkWatch");
    require(s->popup, "installation options");
  };
  options();
  capture(s->popup, "installation-options");
  click(s->popup, "Keep the current installation");
  require(!s->popup && s->state["history"].toArray().isEmpty(),
          "keep unchanged");
  options();
  click(s->popup, "Review migration to Verity");
  waitFor([&] { return find(s->popup, "Confirm installation"); },
          "review migration");
  require(s->popup->accessibleName() == "Review migration",
          "distinct migration review");
  capture(s->popup, "migration");
  click(s->popup, "Confirm installation");
  waitFor([&] { return !s->working && find(s->popup, "Done"); },
          "migration result", 120000);
  capture(s->popup, "migration-result");
  auto entry = [&] { return s->state["history"].toArray().first().toObject(); };
  require(val(entry(), "outcome") == "Installed", val(entry(), "message"));
  click(s->popup, "Previous installation options");
  capture(s->popup, "keep-both");
  for (int n : {0, 1}) {
    if (n)
      options();
    click(s->popup, "Review removal of the previous copy");
    auto name = QString("Confirm removal of the previous copy");
    waitFor([&] { return find(s->popup, name); }, "review removal");
    require(!find(s->popup, name)->isEnabled(),
            "removal requires acknowledgement");
    capture(s->popup, "review-removal");
    if (!n) {
      click(s->popup, "Cancel removal");
      require(s->state["history"].toArray().size() == 1 &&
                  find(s->manager, key),
              "separate cancellation");
      continue;
    }
    auto ack = s->popup->findChild<QCheckBox *>();
    require(ack, "removal acknowledgement");
    ack->setFocus();
    QTest::keyClick(ack, Qt::Key_Space);
    click(s->popup, name);
    waitFor([&] { return !s->working && find(s->popup, "Done"); },
            "removal result", 30000);
    capture(s->popup, "removed");
    require(val(entry(), "outcome") == "Removed" && !find(s->manager, key),
            val(entry(), "message"));
    click(s->popup, "Done");
  }
  click(s->manager, "nav-History");
  capture(s->manager, "migration-history");
  click(s->manager, "Quit Verity");
  click(s->popup, "Quit");
}

static void runDowngrade(Shell *s) {
  using ui::val;
  require(QDir::homePath().startsWith("/tmp/verity-ui-") &&
              qApp->platformName() == "offscreen",
          "isolated picker");
  auto current = [&] {
    for (auto row : s->state["rows"].toArray()) {
      auto r = row.toObject();
      if (val(r, "app") == "LinkWatch" &&
          val(r, "location") ==
              QDir::homePath() + "/Applications/LinkWatch.AppImage")
        return r;
    }
    return QJsonObject{};
  };
  const auto start = val(current(), "local");
  require(!start.isEmpty() && start == val(current(), "latest") &&
              current()["current"].toBool(),
          "expected signed current source");
  auto key = "details-" + val(current(), "id");
  for (int step = 0; step < 2; step++) {
    click(s->compact, key);
    require(s->popup, "details");
    auto box = s->popup->findChild<QComboBox *>();
    auto review = find(s->popup, "Review selected version of LinkWatch");
    require(box && review && !review->isEnabled(), "no default version");
    int target = box->findText("1.0.2", Qt::MatchStartsWith);
    require(target > 0 && box->itemText(target).contains("No updater"),
            "legacy target");
    box->setCurrentIndex(target);
    capture(s->popup, "choose-version");
    click(s->popup, "Review selected version of LinkWatch");
    waitFor([&] { return find(s->popup, "Confirm version change"); },
            "manual downgrade review", 75000);
    auto confirm = find(s->popup, "Confirm version change");
    require(!confirm->isEnabled() && !find(s->popup, "Confirm update"),
            "separate manual confirmation");
    capture(s->popup, "confirm-version");
    if (step == 0) {
      escape(s->popup);
      require(!s->popup && s->state["history"].toArray().isEmpty(),
              "cancel before download");
      continue;
    }
    click(s->popup, "Acknowledge version change");
    capture(s->popup, "approved-version");
    click(s->popup, "Confirm version change");
    waitFor([&] { return !s->working && find(s->popup, "Done"); },
            "version result", 150000);
    capture(s->popup, "result-version");
    auto result = s->state["history"].toArray().first().toObject();
    require(val(result, "outcome") == "Downgraded", val(result, "message"));
    require(val(current(), "local") == "1.0.2" &&
                current()["historical"].toBool() &&
                current()["held"].toBool() && !current()["canUpdate"].toBool(),
            "hold after change");
    click(s->popup, "Done");
  }
  click(s->compact, key);
  capture(s->popup, "held-version");
  click(s->popup, "Resume updates for LinkWatch");
  waitFor([&] { return current()["canUpdate"].toBool(); }, "resume to current");
  click(s->compact, "action-" + val(current(), "id"));
  waitFor([&] { return find(s->popup, "Confirm update"); }, "return to current",
          30000);
  click(s->popup, "Confirm update");
  waitFor([&] { return !s->working && find(s->popup, "Done"); },
          "upgrade from historical", 150000);
  auto result = s->state["history"].toArray().first().toObject();
  require(val(result, "outcome") == "Updated", val(result, "message"));
  require(val(current(), "local") == start && !current()["held"].toBool(),
          "back to current");
  click(s->popup, "Done");
  click(s->compact, "Quit Verity");
  click(s->popup, "Quit");
}

static void exerciseLayout(Shell *s, const QString &theme) {
  // Synthetic rendering fixture. It never sends a review or launch command.
  require(qApp->platformName() == "offscreen" &&
              QDir::homePath().startsWith("/tmp/verity-ui-"),
          "layout test home");
  auto saved = s->state;
  auto rows = saved["rows"].toArray();
  QJsonArray mixed;
  for (const auto &value : rows) {
    auto row = value.toObject();
    auto app = ui::val(row, "app");
    bool direct = app == "LinkWatch", external = app == "Vocum";
    auto version = app == "Verity" ? ui::val(saved, "version")
                   : direct        ? QString("1.1.1")
                   : external      ? QString("1.2.0")
                                   : QString("1.0.0");
    row["local"] = version;
    row["latest"] = direct     ? QString("1.1.2")
                    : external ? QString("1.2.1")
                               : version;
    row["installed"] = true;
    row["method"] = direct     ? "Standalone AppImage"
                    : external ? "pacman"
                               : "Gear Lever";
    row["pending"] = direct || external;
    row["current"] = !direct && !external;
    row["canInstall"] = false;
    row["canUpdate"] = direct;
    row["canLaunch"] = app != "Verity";
    row["running"] = app == "DiskLens";
    row["show"] = app == "DiskLens";
    row["status"] = direct     ? "Update available"
                    : external ? "External update"
                               : "Up to date";
    row["error"] = "";
    mixed.append(row);
  }
  s->state["rows"] = mixed;
  s->state["installed"] = mixed.size();
  s->state["eligible"] = 1;
  s->state["current"] = 2;
  s->state["pending"] = 2;
  s->state["status"] = "Test profile";
  s->state["unqueried"] = false;
  s->state["failed"] = 0;
  s->state["stale"] = false;
  s->state["last"] = QDateTime::currentSecsSinceEpoch();
  s->refreshViews();
  capture(s->manager, theme + "-mixed");
  auto current = mixed;
  for (int i = 0; i < current.size(); ++i) {
    auto row = current[i].toObject();
    const auto app = ui::val(row, "app");
    const auto version = app == "LinkWatch"  ? QString("1.1.2")
                         : app == "DiskLens" ? QString("1.1.1")
                         : app == "Vocum"    ? QString("1.3.0-beta.16")
                                             : ui::val(saved, "version");
    row["method"] = "AppImage · Verity";
    row["local"] = row["latest"] = version;
    row["pending"] = row["canUpdate"] = false;
    row["current"] = true;
    row["channel"] = app == "Vocum" ? "Pre-release" : "Stable";
    row["status"] = "Up to date";
    row["running"] = row["show"] = app == "LinkWatch" || app == "Vocum";
    current[i] = row;
  }
  s->state["rows"] = current;
  s->state["eligible"] = s->state["pending"] = 0;
  s->state["current"] = current.size();
  s->refreshViews();
  capture(s->manager, theme + "-current");
  s->activate("compact");
  capture(s->compact, theme + "-current-panel");
  require(!find(s->compact, "batch") && !find(s->manager, "batch"),
          "up-to-date views omit batch actions");
  s->navigate("Applications");
  s->state["eligible"] = 1;
  s->state["current"] = 2;
  for (int i = 0; i < mixed.size(); i++) {
    auto row = mixed[i].toObject();
    if (row["app"].toString() == "Vocum") {
      row["local"] = "1.3.0-beta.15";
      row["latest"] = "1.3.0-beta.16";
      row["channel"] = "Pre-release";
      row["running"] = true;
      row["show"] = true;
      row["copies"] = 2;
      row["architecture"] = "x86_64-v3";
      row["copy"] = 1;
      mixed[i] = row;
      row["copy"] = 2;
      row["id"] = "second";
      row["method"] = "Standalone AppImage";
      row["running"] = false;
      mixed.append(row);
      break;
    }
  }
  s->state["rows"] = mixed;
  s->state["installed"] = mixed.size();
  s->state["pending"] = 3;
  s->manager->resize(795, 620);
  s->refreshViews();
  capture(s->manager, theme + "-previews");
  s->manager->resize(590, 420);
  capture(s->manager, theme + "-compact");
  s->manager->resize(1100, 690);
  capture(s->manager, theme + "-wide");
  // Exercise the real review UI with the public 0.1.1 release data.
  // There is no matching approval token in the worker. Always cancel.
  const QJsonObject portable{
      {"app", "Verity"},
      {"slug", "verity"},
      {"prior", "0.1.0"},
      {"next", "0.1.1"},
      {"size", 34343468},
      {"channel", "Stable"},
      {"name", "Verity-0.1.1-x86_64.AppImage"},
      {"edition", "x86_64"},
      {"repo", "https://github.com/iruixos/Verity"},
      {"tag", "release-0.1.1"},
      {"method", "Standalone AppImage"},
      {"digest",
       "56f68052d1a67d4190db9d30ed9fbb4de9e7867081399933f334eb3489477ed2"},
      {"requirements", "Requires glibc 2.36+ and desktop graphics. This update "
                       "keeps the current installation path."},
      {"destination", "/home/example/Applications/Verity.AppImage"},
      {"notes", "Example review. Tray indicators, compact History and time "
                "format settings."}};
  auto integrated = portable;
  integrated["gear"] = true;
  integrated["method"] = "Gear Lever";
  integrated["launcher"] =
      "/home/example/.local/share/applications/verity.desktop";
  integrated["destination"] = "/home/example/AppImages/verity.appimage";
  for (const auto &choice : {portable, integrated}) {
    s->review({{"token", 0}, {"choices", QJsonArray{choice}}});
    waitFor([&] { return s->popup && s->popup->isVisible(); },
            "restart dialog");
    auto confirm = find(s->popup, "Update and restart Verity");
    require(confirm && confirm->isEnabled() && find(s->popup, "Cancel review"),
            "restart actions");
    require(confirm->text() == "Update and restart", "explicit restart");
    capture(s->popup,
            theme + (choice["gear"].toBool() ? "-restart-gear" : "-restart"));
    escape(s->popup);
    require(!s->working && !s->popup, "escape cancels restart");
  }
  s->manager->resize(900, 582);
  s->state = saved;
  s->refreshViews();
  QTest::qWait(55);
}

static void exerciseChoices(Shell *s) {
  require(QDir::homePath().startsWith("/tmp/verity-ui-"), "private test home");
  auto linked = [&]() {
    return s->state["links"].toObject()["LinkWatch"].toObject();
  };
  auto field = [s](const QString &name) -> QComboBox * {
    for (auto c : s->manager->findChildren<QComboBox *>())
      if (c->isVisible() && c->accessibleName() == name)
        return c;
    return nullptr;
  };
  auto scrollTo = [s](QWidget *child) {
    for (auto view : s->manager->findChildren<QScrollArea *>())
      if (view->isVisible() && view->widget()->isAncestorOf(child))
        view->ensureWidgetVisible(child, 40, 85);
  };
  require(!find(s->manager, "Link LinkWatch update settings") &&
              field("LinkWatch release channel"),
          "collapsed checks keep the release selector available");
  auto checks = find(s->manager, "checks-LinkWatch");
  require(checks && !checks->isChecked() &&
              checks->accessibleDescription().startsWith("Collapsed."),
          "checks start collapsed");
  scrollTo(checks);
  QTest::mouseClick(checks, Qt::LeftButton);
  QTest::qWait(90);
  require(checks->isChecked() &&
              find(s->manager, "Link LinkWatch update settings"),
          "click expands checks");
  QTest::keyClick(checks, Qt::Key_Return);
  require(!checks->isChecked() &&
              !find(s->manager, "Link LinkWatch update settings"),
          "Return collapses checks");
  click(s->manager, "checks-LinkWatch");
  click(s->manager, "checks-Vocum");
  s->refreshViews();
  QTest::qWait(90);
  require(find(s->manager, "Link Vocum update settings") &&
              find(s->manager, "Link LinkWatch update settings"),
          "expanded checks survive refresh independently");
  click(s->manager, "checks-Vocum");
  capture(s->manager, "check-options");
  click(s->manager, "Link LinkWatch update settings");
  require(s->popup, "link confirmation");
  capture(s->popup, "link-confirmation");
  click(s->popup, "Link settings");
  waitFor(
      [&] {
        return linked()["linked"].toBool() &&
               field("LinkWatch shared schedule");
      },
      "linked client");
  require(!linked()["automatic"].toBool(), "manual schedule preserved");
  auto pause = qobject_cast<QPushButton *>(
      find(s->manager, "Pause checks for LinkWatch"));
  require(pause && pause->menu() && pause->menu()->actions().size() == 7,
          "pause choices");
  scrollTo(pause);
  pause->menu()->actions().back()->trigger();
  waitFor([&] { return linked()["pause_until"].toInteger() == 1; },
          "indefinite pause");
  auto global = qobject_cast<QPushButton *>(
      find(s->manager, "Pause checks for all apps"));
  require(global && global->menu()->actions().size() == 7, "global pauses");
  global->menu()->actions().front()->trigger();
  waitFor(
      [&] {
        return s->state["pauseAll"].toInteger() >
               QDateTime::currentSecsSinceEpoch() + 21590;
      },
      "6 hour pause");
  if (find(s->manager, "Dismiss message"))
    click(s->manager, "Dismiss message");
  auto schedule = field("LinkWatch shared schedule");
  require(schedule && schedule->currentText() == "Manual only",
          "linked manual schedule");
  scrollTo(schedule);
  capture(s->manager, "linked-settings");
  // A supervisor replaces the profile atomically when saving from a peer.
  auto value = linked();
  value["include_prereleases"] = true;
  value["generation"] = value["generation"].toInt() + 1;
  QSaveFile changed(s->state["syncDir"].toString() + "/linkwatch.json");
  require(changed.open(QIODevice::WriteOnly) &&
              changed.setPermissions(QFile::ReadOwner | QFile::WriteOwner) &&
              changed.write(
                  QJsonDocument(value).toJson(QJsonDocument::Compact)) > 0 &&
              changed.commit(),
          "private profile save");
  waitFor(
      [&] {
        auto ch = field("LinkWatch release channel");
        return ch && ch->currentIndex() == 1;
      },
      "peer channel watcher");
  auto ch = field("LinkWatch release channel");
  ch->setFocus(Qt::TabFocusReason);
  QTest::keyClick(ch, Qt::Key_Up);
  waitFor([&] { return !linked()["include_prereleases"].toBool(); },
          "save from Verity");
  click(s->manager, "Resume checks for all apps");
  waitFor([&] { return s->state["pauseAll"].toInteger() == 0; },
          "remove global pause");
  require(linked()["pause_until"].toInteger() == 1,
          "individual pause retained");
  click(s->manager, "Resume checks for LinkWatch");
  waitFor([&] { return linked()["pause_until"].toInteger() == 0; },
          "remove individual pause");
  click(s->manager, "Unlink LinkWatch update settings");
  click(s->popup, "Unlink");
  waitFor([&] { return !linked()["linked"].toBool(); }, "unlink");
  qInfo() << "PASS linked settings, bidirectional channel, 7 global and "
             "per-app pauses";
}
// Simulate Qt's delayed help event. No separate tooltip window should
// appear, even on the Wayland panel without an xdg_toplevel parent.
static void checkPanelHelp(Shell *s, int scale) {
  auto panel = s->compact.data();
  auto tip = panel->findChild<QLabel *>("panelHint");
  require(tip && !tip->isWindow() && !tip->isVisible(), "in-panel hint");
  const auto focus = QApplication::focusWidget();
  const auto windows = QApplication::topLevelWidgets();
  for (auto name : {"check", "Settings", "Dismiss compact panel",
                    "Update history", "Quit Verity"}) {
    auto b = find(panel, name);
    require(b, QString("missing tooltip control ") + name);
    const auto point = b->rect().center();
    QHelpEvent event(QEvent::ToolTip, point, b->mapToGlobal(point));
    QApplication::sendEvent(b, &event);
    require(tip->isVisible() && tip->window() == panel &&
                tip->text() == b->accessibleName() &&
                panel->rect().contains(tip->geometry()) &&
                tip->testAttribute(Qt::WA_TransparentForMouseEvents),
            QString("hint visible inside panel: ") + name);
    if (QString(name) == "Settings")
      capture(panel, "tray-hint-" + QString::number(scale));
    require(QApplication::focusWidget() == focus &&
                QApplication::topLevelWidgets().size() == windows.size(),
            "hint took focus or opened a window");
    QEvent leave(QEvent::Leave);
    QApplication::sendEvent(b, &leave);
    require(!tip->isVisible(), "stale hint");
  }
  qInfo() << "PASS tray hints without windows or focus changes" << scale;
}

static void checkQuitSize(Shell *s, int scale) {
  const auto room = s->parentWindow()->screen()->availableGeometry().size();
  s->requestQuit();
  auto d = s->popup.data();
  require(d && find(d, "Quit") && find(d, "Cancel"), "Quit controls");
  const auto compact = d->size();
  d->resize(1272, 921);
  d->resize(598, 335);
  require(d->size() == compact &&
              d->height() <= ui::px(qRound(230 * ui::textScale())) &&
              d->height() <= room.height() && d->width() <= room.width(),
          "Quit inherited another window's size");
  require(d->focusWidget() == find(d, "Cancel"), "Quit should focus Cancel");
  capture(d, "quit-" + QString::number(scale));
  escape(d);
  require(!s->quitting && !s->popup, "cancel quit");
}

static void checkLoginNotice(Shell *s) {
  const auto saved = s->state;
  const auto dismiss = "Dismiss login notice for this session";
  const QString notice = "Start at login points to another Verity copy.";
  auto test = saved;
  test["loginNotice"] = notice;
  s->handle(test);
  QTest::qWait(60);
  click(s->manager, dismiss);
  s->refreshViews();
  QTest::qWait(60);
  require(!find(s->manager, dismiss), "session login dismissal");
  s->navigate("Settings");
  QTest::qWait(60);
  bool visible = false;
  for (auto label : s->manager->findChildren<QLabel *>())
    visible |= label->isVisible() && label->text() == notice;
  require(visible, "login information remains in Settings");
  test["loginNotice"] = "The login shortcut differs from this launch.";
  s->handle(test);
  QTest::qWait(60);
  require(find(s->manager, dismiss), "a changed warning must reappear");
  test["warning"] = "Recovery needed.";
  s->handle(test);
  QTest::qWait(60);
  require(!find(s->manager, dismiss), "no dismissal of safety warnings");
  s->handle(saved);
  s->navigate("Applications");
  QTest::qWait(60);
  qInfo() << "PASS login dismissal, persistent Settings explanation, safety "
             "warnings";
}

// Size changes run through the live settings controls. Inspect the actual
// popup viewport, including the last item's lower edge on two-option lists.
static void exerciseWindows(Shell *s) {
  const auto area = s->compact->screen()->availableGeometry();
  qInfo() << "Screen" << area;
  require(s->state["rows"].toArray().size() == 5, "five applications");
  auto check = [&](QWidget *w, const QString &name, int scale) {
    capture(w, name);
    require(w->width() <= area.width() && w->height() <= area.height(),
            name + " exceeds display");
    if (auto sc = w->findChild<QScrollArea *>()) {
      auto bar = sc->verticalScrollBar();
      qInfo().noquote() << name << "scroll range" << bar->maximum();
      if (bar->maximum() > 0 && name != "settings") {
        const int spare =
            area.height() - w->height() - (w == s->compact ? 18 : 50);
        require(spare < 5, name + " unnecessary scrolling");
      }
    }
    if (scale == 100 && area.width() >= 1100 && area.height() >= 768) {
      if (w == s->manager)
        require(w->width() >= 920 && !s->slim, "full manager on first open");
    }
  };
  check(s->compact, "tray-100", 100);
  // Desktop font scaling is already reflected in the 100% panel. The
  // independent tray zoom should scale that width until it hits the screen.
  const int initialTrayWidth = s->compact->width();
  require(initialTrayWidth >=
              qMin(qRound(382 * ui::textScale()), area.width() - 10),
          "tray fits desktop font");
  checkPanelHelp(s, 100);
  checkQuitSize(s, 100);
  click(s->compact, "Open application manager");
  check(s->manager, "applications-100", 100);
  checkLoginNotice(s);
  auto group = [&] {
    return s->state["copyGroups"].toArray().at(0).toObject();
  };
  const auto copies = group()["copies"].toArray();
  require(copies.size() == 2, "duplicates found");
  click(s->manager, "compare-copies");
  capture(s->popup, "compare");
  click(s->popup, "track-" + ui::val(copies.first().toObject(), "id"));
  waitFor(
      [&] {
        return group()["selected"].toBool() &&
               s->state["rows"].toArray().size() == 4;
      },
      "tracked one");
  click(s->manager, "compare-copies");
  capture(s->popup, "tracking");
  click(s->popup, "Track all LinkWatch copies");
  waitFor(
      [&] {
        return !group()["selected"].toBool() &&
               s->state["rows"].toArray().size() == 5;
      },
      "track all");
  s->navigate("About");
  check(s->manager, "about-100", 100);
  s->navigate("Settings");
  QTest::qWait(90);
  if (find(s->manager, "Dismiss message"))
    click(s->manager, "Dismiss message");
  const auto scroller = [&] { return s->manager->findChild<QScrollArea *>(); };
  QTest::qWait(155);
  auto section = [&](int n) {
    auto button = find(s->manager, "settings-section-" + QString::number(n));
    if (button) {
      click(s->manager, "settings-section-" + QString::number(n));
      require(button->isChecked(), "selected section highlighted");
    } else {
      auto nav = qobject_cast<QPushButton *>(find(s->manager, "nav-Settings"));
      require(nav && nav->menu() && nav->menu()->actions().size() == 3,
              "compact Settings menu");
      nav->menu()->actions().at(n)->trigger();
    }
    const auto expected =
        scroller()->widget()->layout()->itemAt(n)->widget()->y();
    require(scroller()->verticalScrollBar()->value() ==
                qMin(expected, scroller()->verticalScrollBar()->maximum()),
            "jump to Settings section");
  };
  for (auto name : {"LinkWatch", "DiskLens", "Vocum", "Verity"}) {
    int icons = 0;
    for (auto label : s->manager->findChildren<QLabel *>())
      if (label->property("key").toString() ==
          QString("settings-icon-") + name) {
        require(!label->pixmap().isNull(), "missing settings artwork");
        ++icons;
      }
    require(icons == 1, QString("single settings icon for ") + name);
  }
  section(1);
  capture(s->manager, "settings-channels");
  section(2);
  capture(s->manager, "settings-downloads");
  section(0);
  require(scroller()->verticalScrollBar()->value() == 0, "back to General");
  qInfo() << "PASS Settings navigation and one official icon per app";
  require(!find(s->manager, "Reduce motion"), "use desktop motion preference");
  const auto clock = [&]() -> QComboBox * {
    for (auto combo : s->manager->findChildren<QComboBox *>())
      if (combo->isVisible() && combo->accessibleName() == "Time format")
        return combo;
    return nullptr;
  };
  const auto feedback = [&] {
    for (auto label : s->manager->findChildren<QLabel *>())
      if (label->property("key") == "settings-feedback" && label->isVisible() &&
          label->text() == "Settings saved.")
        return true;
    return false;
  };
  require(clock() && scroller() && clock()->count() == 3 &&
              clock()->currentText() == "System",
          "clock setting");
  clock()->setFocus();
  auto bar = scroller()->verticalScrollBar();
  bar->setValue(clock()->mapTo(scroller()->widget(), QPoint()).y() - 111);
  const int pos = bar->value();
  const auto viewportY = [&] {
    return clock()->mapTo(scroller()->viewport(), QPoint()).y();
  };
  const int y = viewportY();
  auto checkPosition = [&] {
    require(pos == scroller()->verticalScrollBar()->value() && y == viewportY(),
            "settings save moved viewport");
    require(s->manager->focusWidget() == clock(),
            "settings control lost focus");
  };
  require((pos > 0 || !bar->maximum()) && y >= 0, "time format is visible");
  QTest::keyClick(clock(), Qt::Key_Down);
  waitFor(
      [&] {
        return s->state["settings"].toObject()["time_format"] == "12-hour" &&
               feedback();
      },
      "save receipt");
  checkPosition();
  capture(s->manager, "settings-saved");
  s->refreshViews();
  s->refreshViews();
  QTest::qWait(90);
  checkPosition();
  waitFor([&] { return !feedback(); }, "receipt expired");
  checkPosition();
  clock()->showPopup();
  QTest::qWait(50);
  auto choices = clock()->view();
  const auto target = choices->visualRect(clock()->model()->index(2, 0));
  QTest::mouseClick(choices->viewport(), Qt::LeftButton, {}, target.center());
  waitFor(
      [&] {
        return s->state["settings"].toObject()["time_format"] == "24-hour" &&
               feedback();
      },
      "mouse setting");
  checkPosition();
  qInfo() << "PASS settings position, keyboard and mouse, consecutive "
             "refreshes, expiry"
          << pos << y;
  auto inspect = [&](int percent) {
    auto sc = s->manager->findChild<QScrollArea *>();
    require(sc, "settings scroller");
    QTest::qWait(70);
    for (auto combo : s->manager->findChildren<QComboBox *>()) {
      if (!combo->isVisible() || !combo->isEnabled())
        continue;
      sc->ensureWidgetVisible(combo);
      combo->setFocus();
      combo->showPopup();
      QTest::qWait(30);
      auto view = combo->view();
      const auto last =
          view->visualRect(combo->model()->index(combo->count() - 1, 0));
      const auto first = view->visualRect(combo->model()->index(0, 0));
      const auto bounds = view->viewport()->rect();
      const auto name = combo->accessibleName();
      qInfo().noquote() << "Dropdown" << name << combo->count() << first << last
                        << bounds << view->verticalScrollBar()->maximum();
      if (combo->count() == 2 || name == "Tray window scale")
        capture(view->window(), "menu-" + QString::number(combo->count()) +
                                    "-" + QString::number(percent));
      require(view->isVisible() && first.isValid() && last.isValid() &&
                  first.top() >= 0 && last.bottom() <= bounds.bottom() &&
                  view->verticalScrollBar()->maximum() == 0,
              name + " clipped options");
      combo->hidePopup();
      QTest::qWait(20);
    }
  };
  inspect(100);
  auto scale = [&](const QString &key, const QString &title, int percent) {
    auto value = [&] { return s->state["settings"].toObject()[key].toInt(); };
    if (value() == percent)
      return;
    for (auto c : s->manager->findChildren<QComboBox *>()) {
      if (c->accessibleName() != title || !c->isVisible())
        continue;
      const int index = (percent - 100) / 25;
      require(c->itemText(index) == QString::number(percent) + "%",
              "percentage option");
      scroller()->ensureWidgetVisible(c);
      c->setFocus();
      c->setCurrentIndex(index);
      Q_EMIT c->activated(index);
      waitFor([&] { return value() == percent; }, "scale setting");
      auto focused = s->manager->focusWidget();
      require(focused && focused->accessibleName() == title,
              "focus stays on " + title);
      const auto y = focused->mapTo(scroller()->viewport(), QPoint()).y();
      require(y >= 0 &&
                  y + focused->height() <= scroller()->viewport()->height(),
              "scale setting remains visible: " + title);
      return;
    }
    require(false, "missing scale control");
  };
  auto sizes = [&](int tray, int main) {
    scale("tray_scale", "Tray window scale", tray);
    scale("manager_scale", "Main window scale", main);
    require(ui::zoom == main, "manager zoom did not leak");
    require(s->state["settings"].toObject()["tray_scale"].toInt() == tray,
            "independent zoom");
  };
  for (auto value : {125, 150, 175, 200}) {
    sizes(value, value);
    const auto suffix = "-" + QString::number(value);
    const auto before = s->manager->size();
    s->manager->resize(675, 481);
    require(s->manager->width() >= before.width() &&
                s->manager->height() >= before.height(),
            "restored undersized Settings");
    capture(s->manager, "settings" + suffix);
    if (value == 200)
      inspect(value);
    s->navigate("Applications");
    check(s->manager, "applications" + suffix, value);
    s->navigate("About");
    check(s->manager, "about" + suffix, value);
    s->activate("compact");
    check(s->compact, "tray" + suffix, value);
    checkPanelHelp(s, value);
    checkQuitSize(s, value);
    require(s->compact->width() == qMin(qRound(initialTrayWidth * value / 100.),
                                        area.width() - 10),
            "tray zoom");
    s->navigate("Settings");
    QTest::qWait(90);
  }
  sizes(125, 150);
  s->activate("compact");
  capture(s->compact, "independent-tray");
  s->navigate("Applications");
  capture(s->manager, "independent-manager");
  s->requestQuit();
  click(s->popup, "Quit");
  require(s->quitting, "quit after window tests");
  qInfo() << "PASS duplicate tracking, dropdowns, layout and all scales";
}

static void exerciseAlerts(Shell *s) {
  require(qApp->platformName() == "offscreen" &&
              QDir::homePath().startsWith("/tmp/verity-ui-"),
          "isolated alert test");
  const QLocale original;
  QLocale::setDefault(QLocale(QLocale::English, QLocale::UnitedStates));
  for (const auto &[hour, twelve, twentyFour] :
       QList<std::tuple<int, QString, QString>>{{0, "12:07 AM", "00:07"},
                                                {12, "12:07 PM", "12:07"},
                                                {23, "11:07 PM", "23:07"}}) {
    const auto local = QDateTime(QDate(2026, 12, 29), QTime(hour, 7));
    const auto t = local.toSecsSinceEpoch();
    require(ui::localTimestamp(t, "12-hour").endsWith(twelve) &&
                ui::localTimestamp(t, "24-hour").endsWith(twentyFour) &&
                ui::localTimestamp(t, "System") ==
                    QLocale().toString(local, QLocale::ShortFormat) &&
                ui::localTimestamp(0, "24-hour") == "Never",
            "local clock format");
  }
  QLocale::setDefault(original);
  auto icon = [s] {
    return s->tray.icon().pixmap(QSize(22, 22), 1.0).toImage();
  };
  const auto warning = icon();
  require(!find(s->compact, "batch") &&
              s->state["unreadFailures"].toInt() == 1 &&
              s->tray.toolTip().contains("History"),
          "failure indicator with no updates");
  capture(s->compact, "panel-warning");
  click(s->compact, "1 failed action · View history");
  auto failure = [s] { return find(s->manager, "history-48"); };
  auto details = [s] {
    for (auto text : s->manager->findChildren<QLabel *>())
      if (text->isVisible() && text->text().startsWith("Test failure."))
        return true;
    return false;
  };
  require(s->page == "History" && failure() && failure()->hasFocus() &&
              !failure()->isChecked() && !details(),
          "history initially collapsed");
  capture(s->manager, "history-closed");
  // Exercise the actual visible and accessible dates in the current
  // locale, including an unchanged alert while preferences refresh.
  const auto initial = s->state;
  const auto recorded = QDateTime::fromSecsSinceEpoch(
      initial["history"].toArray().first().toObject()["at"].toInteger());
  for (const auto &choice : QStringList{"12-hour", "24-hour"}) {
    auto changed = initial;
    auto prefs = initial["settings"].toObject();
    prefs["time_format"] = choice;
    changed["settings"] = prefs;
    s->handle(changed);
    const auto expected =
        original.toString(recorded.date(), QLocale::ShortFormat) + " " +
        original.toString(recorded.time(),
                          choice == "12-hour" ? "h:mm AP" : "HH:mm");
    waitFor(
        [&] {
          auto row = failure();
          if (!row || !row->accessibleName().endsWith(expected))
            return false;
          for (auto label : row->findChildren<QLabel *>())
            if (label->isVisible() && label->text() == expected)
              return true;
          return false;
        },
        "localized clock in history");
    require(!failure()->isChecked() && icon() == warning,
            "changing clock leaves history and alert intact");
    capture(s->manager, "history-" + choice);
  }
  s->handle(initial);
  waitFor([&] { return failure() && !failure()->isChecked(); },
          "restore desktop clock");
  click(s->manager, "history-47");
  require(icon() == warning && find(s->manager, "history-47")->isChecked(),
          "reading another entry does not dismiss a failure");
  QTest::mouseClick(failure(), Qt::LeftButton);
  waitFor([&] { return !s->state["unreadFailures"].toInt() && details(); },
          "read failure and reveal details");
  const auto normal = icon();
  require(normal != warning && failure()->isChecked() &&
              find(s->manager, "history-47")->isChecked(),
          "independent history reflow");
  capture(s->manager, "history-open");
  QTest::keyClick(failure(), Qt::Key_Return);
  require(!details() && !failure()->isChecked(), "collapse history again");
  s->navigate("Applications");
  const auto originalState = s->state;
  require(!find(s->manager, "batch"), "no empty manager batch action");
  auto state = originalState;
  state["pending"] = 1;
  state["eligible"] = 1;
  s->handle(state);
  QTest::qWait(40);
  const auto update = icon();
  require(update != normal && update != warning && find(s->manager, "batch"),
          "ready update badge and manager action");
  state["pending"] = 2;
  s->handle(state);
  require(icon() == warning && find(s->manager, "batch"),
          "review takes precedence");
  state["eligible"] = 0;
  s->handle(state);
  require(icon() == warning && !find(s->manager, "batch"),
          "review-only hides batch");
  s->handle(originalState);
  require(normal == icon(), "normal icon restored");
  QPixmap sample(324, 210);
  sample.fill(QColor("#19191e"));
  QPainter painter(&sample);
  painter.fillRect(0, 105, 324, 105, QColor("#f6f6f8"));
  for (int y : {0, 105}) {
    int x = 0;
    for (auto badge :
         {ui::Badge::Normal, ui::Badge::Updates, ui::Badge::Attention}) {
      const auto tray = ui::trayIcon(badge);
      tray.paint(&painter, QRect(x + 22, y + 4, 64, 64));
      int offset = 8;
      for (int size : {16, 22, 32}) {
        auto pix = tray.pixmap(QSize(size, size), 1.0);
        require(pix.size() == QSize(size, size), "native tray pixmap size");
        painter.drawPixmap(x + offset, y + 84 - size / 2, pix);
        offset += size + 10;
      }
      x += 108;
    }
  }
  painter.end();
  require(sample.save(QDir(qEnvironmentVariable("VERITY_UI_CAPTURE"))
                          .filePath("tray-icons.png")),
          "tray samples");
  s->requestQuit();
  click(s->popup, "Quit");
  qInfo() << "PASS tray indicators, failure review, collapsed history, batch "
             "visibility and clock";
}

static void exerciseSpectrum(Shell *s) {
  click(s->manager, "nav-Settings");
  auto control = [&](const QString &name) -> QComboBox * {
    for (auto combo : s->manager->findChildren<QComboBox *>())
      if (combo->isVisible() && combo->accessibleName() == name)
        return combo;
    return nullptr;
  };
  auto choose = [&](const QString &name, const QString &option,
                    const QString &key, const QString &shot = {}) {
    auto box = control(name);
    auto sc = s->manager->findChild<QScrollArea *>();
    require(box && sc && box->findText(option) >= 0, name + " option");
    sc->ensureWidgetVisible(box);
    box->setFocus();
    box->showPopup();
    QTest::qWait(45);
    auto view = box->view();
    const auto item = [&](int i) {
      return view->visualRect(box->model()->index(i, 0));
    };
    require(view->isVisible() && item(0).top() >= 0 &&
                item(box->count() - 1).bottom() < view->viewport()->height() &&
                view->verticalScrollBar()->maximum() == 0,
            name + " menu clipped");
    if (!shot.isEmpty())
      capture(view->window(), shot);
    QTest::mouseClick(view->viewport(), Qt::LeftButton, {},
                      item(box->findText(option)).center());
    waitFor([&] { return s->state["settings"].toObject()[key] == option; },
            "appearance setting");
    require(control(name) && control(name)->currentText() == option,
            name + " refreshed");
  };
  auto verifyMark = [&](bool spectrum) {
    auto render = [](const QIcon &icon) {
      return icon.pixmap(64, 64).toImage();
    };
    const auto mark = render(
        QIcon(spectrum ? ":/verity-mark-spectrum.svg" : ":/verity-mark.svg"));
    require(!mark.isNull() && mark == render(qApp->windowIcon()) &&
                mark == render(s->manager->windowIcon()) &&
                mark == render(ui::trayIcon(ui::Badge::Normal)),
            "theme follows window and tray icons");
    return std::make_tuple(mark, render(ui::trayIcon(ui::Badge::Updates)),
                           render(ui::trayIcon(ui::Badge::Attention)),
                           render(s->tray.icon()));
  };
  require(!control("Spectrum accent"), "no accent outside Spectrum");
  const auto original = verifyMark(false);
  choose("Appearance", "Spectrum", "theme", "appearance-options");
  const auto changed = verifyMark(true);
  require(std::get<0>(changed) != std::get<0>(original) &&
              std::get<1>(changed) != std::get<1>(original) &&
              std::get<2>(changed) != std::get<2>(original) &&
              std::get<3>(changed) != std::get<3>(original),
          "all three tray states recoloured");
  auto box = control("Spectrum accent");
  require(ui::isSpectrum() && ui::isDark() && box && box->count() == 5 &&
              box->currentText() == "Purple",
          "default Spectrum accent");
  for (const auto &a : ui::spectrumAccents()) {
    choose("Spectrum accent", a.name, "spectrum_accent",
           a.name == "Blue" ? "spectrum-options" : "");
    require(ui::colors().accent == a.link && ui::selectionColor() == a.swatch &&
                qApp->palette().color(QPalette::Highlight) == QColor(a.swatch),
            "Spectrum " + a.name);
    capture(s->manager, "spectrum-settings-" + a.name);
  }
  require(verifyMark(true) == changed,
          "Spectrum logo stays consistent for every trim");
  choose("Appearance", "Dark", "theme");
  require(verifyMark(false) == original, "restore standard artwork");
  require(!ui::isSpectrum() && !control("Spectrum accent") && ui::isDark(),
          "return to original dark theme");
  choose("Appearance", "Spectrum", "theme");
  require(control("Spectrum accent") &&
              control("Spectrum accent")->currentText() == "Tangerine",
          "remember Spectrum accent");
  choose("Spectrum accent", "Purple", "spectrum_accent");
  click(s->manager, "nav-About");
  capture(s->manager, "spectrum-about");
  click(s->manager, "nav-Applications");
  exerciseLayout(s, "spectrum");
  s->setting("theme", "Light");
  waitFor([&] { return !ui::isSpectrum() && !ui::isDark(); },
          "restore light palette");
  require(verifyMark(false) == original, "light mode standard artwork");
  qInfo() << "PASS Spectrum, all icons, five accents, full menus, persistence "
             "and reset";
}

static void exerciseUninstall(Shell *s) {
  require(QDir::homePath().startsWith("/tmp/verity-ui-") &&
              QGuiApplication::platformName() == "offscreen",
          "disposable removal profile");
  using ui::val;
  auto current = [&]() {
    for (auto v : s->state["rows"].toArray()) {
      auto item = v.toObject();
      if (val(item, "app") == "LinkWatch")
        return item;
    }
    return QJsonObject();
  };
  click(s->compact, "manager");
  // A worker refresh during a mouse or AT-SPI press must not destroy its
  // target.
  auto history = find(s->manager, "nav-History");
  require(history, "History navigation");
  QTest::mousePress(history, Qt::LeftButton);
  s->refreshViews();
  require(history == find(s->manager, "nav-History"),
          "inventory refresh interrupted a mouse press");
  QTest::mouseRelease(history, Qt::LeftButton);
  waitFor([&] { return find(s->manager, "Uninstall backups") != nullptr; },
          "History after inventory refresh");
  auto applications = find(s->manager, "nav-Applications");
  require(applications, "Applications navigation");
  applications->animateClick();
  s->refreshViews();
  waitFor(
      [&] {
        return find(s->manager, "details-" + val(current(), "id")) != nullptr;
      },
      "accessible press across an inventory refresh");
  auto review = [&] {
    auto row = current();
    require(row["canUninstall"].toBool() &&
                val(row, "location").startsWith(QDir::homePath() + "/"),
            "managed LinkWatch");
    click(s->manager, "details-" + val(row, "id"));
    capture(s->popup, "uninstall-details");
    click(s->popup, "Review uninstall of LinkWatch");
    waitFor([&] { return s->popup && find(s->popup, "file-review-confirm"); },
            "uninstall review");
    auto keep = find(s->popup, "keep-profile");
    require(keep && keep->isChecked() &&
                !find(s->popup, "Confirm uninstall of LinkWatch")->isEnabled(),
            "keep data by default");
  };
  review();
  capture(s->popup, "uninstall");
  click(s->popup, "file-review-confirm");
  click(s->popup, "keep-profile");
  require(!find(s->popup, "Confirm uninstall of LinkWatch")->isEnabled(),
          "settings change cancels approval");
  escape(s->popup);
  require(QFile::exists(val(current(), "location")) &&
              s->state["history"].toArray().isEmpty(),
          "cancel keeps all files");
  review();
  click(s->popup, "keep-profile");
  click(s->popup, "file-review-confirm");
  capture(s->popup, "uninstall-profile");
  click(s->popup, "Confirm uninstall of LinkWatch");
  waitFor(
      [&] {
        return s->popup && !s->working &&
               s->popup->accessibleName() == "Uninstall results";
      },
      "uninstall results", 30000);
  capture(s->popup, "uninstalled");
  require(!current()["installed"].toBool() &&
              !QFile::exists(QDir::homePath() +
                             "/.config/iruixos-linkwatch/settings.json"),
          "removed managed image and opted-in settings");
  click(s->popup, "View history");
  click(s->manager, "Uninstall backups");
  waitFor(
      [&] { return s->popup && find(s->popup, "Review restore of LinkWatch"); },
      "backup list");
  capture(s->popup, "backups");
  click(s->popup, "Review restore of LinkWatch");
  waitFor([&] { return s->popup && find(s->popup, "file-review-confirm"); },
          "restore review");
  auto confirm = find(s->popup, "Confirm restore of LinkWatch");
  require(confirm && !confirm->isEnabled(), "restore needs separate approval");
  click(s->popup, "file-review-confirm");
  capture(s->popup, "restore");
  click(s->popup, "Confirm restore of LinkWatch");
  waitFor(
      [&] {
        return s->popup && !s->working &&
               s->popup->accessibleName() == "Restore results";
      },
      "restore results", 30000);
  capture(s->popup, "restored");
  require(current()["canLaunch"].toBool() && current()["canUninstall"].toBool(),
          "restored installation");
  click(s->popup, "View history");
  capture(s->manager, "uninstall-history");
  click(s->manager, "Uninstall backups");
  waitFor([&] { return s->popup && find(s->popup, "Close backups"); },
          "empty backups");
  require(!find(s->popup, "Review restore of LinkWatch"), "consumed backup");
  capture(s->popup, "backups-empty");
  click(s->popup, "Close backups");
  s->requestQuit();
  click(s->popup, "Quit");
  qInfo() << "PASS uninstall review, cancel, changed consent, offline restore, "
             "accessible controls and history";
}

void runDriver(Shell *s) {
  using ui::val;
  waitFor([&] { return s->state.contains("kind"); }, "initial inventory");
  auto exposed = [&] { return s->compact && s->compact->isVisible(); };
  require(exposed(), "compact launch");
  require(s->state.value("rows").toArray().size() >= 4, "catalog");
  require(!qApp->windowIcon().pixmap(48, 48).isNull(), "Verity icon");
  if (qEnvironmentVariableIsSet("VERITY_UI_UNINSTALL"))
    return exerciseUninstall(s);
  if (qEnvironmentVariableIsSet("VERITY_UI_ALERTS"))
    return exerciseAlerts(s);
  if (qEnvironmentVariableIsSet("VERITY_UI_LAYOUT"))
    return exerciseWindows(s);
  capture(s->compact, "panel");
  if (qEnvironmentVariableIsSet("VERITY_UI_PORTAL_TEST")) {
    require(QDir::homePath().startsWith("/tmp/verity-portal-"),
            "private portal test home");
    auto reduced = [s] {
      auto link = dynamic_cast<ui::BrandCredit *>(find(s->manager, "website"));
      return link && link->reducedMotion();
    };
    s->navigate("About");
    waitFor([&] { return ui::isDark() && reduced(); },
            "portal dark and reduced");
    qInfo() << "PORTAL initial";
    waitFor([&] { return !ui::isDark() && !reduced(); }, "portal change");
    s->setting("theme", "Spectrum");
    waitFor([&] { return ui::isSpectrum(); }, "manual override");
    qInfo() << "PORTAL override";
    waitFor([&] { return reduced(); }, "second signal");
    require(ui::isSpectrum(), "desktop must not reset override");
    s->requestQuit();
    click(s->popup, "Quit");
    return;
  }
  if (qEnvironmentVariableIsSet("VERITY_UI_LAUNCH_TEST")) {
    require(QDir::homePath().startsWith("/tmp/verity-ui-") &&
                qApp->platformName() == "xcb" &&
                qEnvironmentVariable("VERITY_ISOLATED_X11") == "1",
            "offline X11 root");
    int count = 0;
    for (auto value : s->state["rows"].toArray()) {
      auto row = value.toObject();
      if (val(row, "app") != "LinkWatch")
        continue;
      count++;
      require(row["canLaunch"].toBool(), "trusted launchable instance");
      auto path = val(row, "location");
      if (!path.endsWith("LinkWatch-2.AppImage"))
        continue;
      click(s->compact, "launch-" + val(row, "id"));
      waitFor(
          [&] {
            QProcess proc;
            proc.start("/usr/bin/xdotool", {"search", "--onlyvisible", "--name",
                                            "LinkWatch.*1[.]1[.]1"});
            return proc.waitForFinished(500) && proc.exitCode() == 0;
          },
          "LinkWatch application window", 18000);
      for (int i : {1, 2}) {
        QFile f(QDir::homePath() +
                QString("/Applications/LinkWatch-%1.AppImage").arg(i));
        require(f.open(QIODevice::ReadOnly), "local instance");
        bool free = flock(f.handle(), LOCK_EX | LOCK_NB) == 0;
        require(free == (i == 1),
                "only the selected instance should hold the shared lock");
      }
      // Openbox honours _NET_ACTIVE_WINDOW. Require the same window and
      // process when requesting the running copy from either row.
      auto active = [] {
        QProcess proc;
        proc.start("/usr/bin/xdotool", {"getactivewindow", "getwindowname"});
        if (!proc.waitForFinished(500) || proc.exitCode())
          return QString();
        return QString::fromUtf8(proc.readAllStandardOutput()).trimmed();
      };
      auto windows = [] {
        QProcess proc;
        proc.start("/usr/bin/xdotool", {"search", "--onlyvisible", "--name",
                                        "LinkWatch.*1[.]1[.]1"});
        if (!proc.waitForFinished(500) || proc.exitCode())
          return QByteArray();
        return proc.readAllStandardOutput().trimmed();
      };
      const auto original = windows();
      require(!original.isEmpty() && !original.contains('\n'),
              "one LinkWatch window");
      for (auto candidate : s->state.value("rows").toArray()) {
        const auto current = candidate.toObject();
        if (val(current, "app") != "LinkWatch")
          continue;
        require(current["show"].toBool() &&
                    (current["running"].toBool() ==
                     (val(current, "id") == val(row, "id"))),
                "only exact copy marked running");
        s->navigate("Applications");
        waitFor([&] { return active().contains("Verity"); },
                "X11 foreground manager");
        auto key = "launch-" + val(current, "id");
        auto control = find(s->manager, key);
        require(control &&
                    control->accessibleName().startsWith("Show LinkWatch"),
                "running action");
        click(s->manager, key);
        waitFor([&] { return active().contains("LinkWatch"); },
                "X11 raises existing window");
        require(windows() == original, "no duplicate window");
      }
      qInfo() << "PASS X11 Show on both rows reactivates the same window";
      s->manager->hide();
      qInfo() << "PASS verified launch selection and running lock";
    }
    require(count == 2, "two separate copies");
    s->activate("compact");
    QTest::qWait(180);
    click(s->compact, "Quit Verity");
    click(s->popup, "Quit");
    return;
  }
  if (qEnvironmentVariable("VERITY_UI_TRANSACTION") == "migrate")
    return runMigration(s);
  if (qEnvironmentVariable("VERITY_UI_TRANSACTION") == "downgrade") {
    runDowngrade(s);
    return;
  }
  if (qEnvironmentVariableIsSet("VERITY_UI_TRANSACTION")) {
    runTransaction(s, qEnvironmentVariable("VERITY_UI_TRANSACTION") == "batch");
    return;
  }
  escape(s->compact);
  require(!exposed(), "Escape dismisses compact panel");
  s->toggle(true);
  QTest::qWait(90);
  require(exposed(), "tray activation reopens");
  s->toggle(true);
  require(!exposed(), "second activation closes");
  s->activate("compact");
  QTest::qWait(60);
  auto rows = s->state.value("rows").toArray();
  bool reviewed = false;
  for (auto v : rows) {
    auto r = v.toObject();
    if (val(r, "app") != "LinkWatch")
      continue;
    click(s->compact, "details-" + val(r, "id"));
    require(s->popup, "open details");
    capture(s->popup, "details");
    if (auto e = s->popup->findChild<QPlainTextEdit *>())
      require(e->toPlainText().simplified() == val(r, "notes").simplified(),
              "plain release notes");
    escape(s->popup);
    require(!s->popup, "close details");
    if (!r["canInstall"].toBool() && !r["canUpdate"].toBool())
      continue;
    click(s->compact, "action-" + val(r, "id"));
    waitFor([&] { return !s->popup.isNull(); }, "review appeared");
    auto approval =
        find(s->popup, r["canInstall"].toBool() ? "Confirm installation"
                                                : "Confirm update");
    require(approval, "review confirmation");
    if (!approval->isEnabled()) {
      auto dialog = s->popup.data();
      const auto options = dialog->findChildren<QPushButton *>("edition");
      require(options.size() > 1 && !dialog->findChild<QComboBox *>(),
              "direct edition choices");
      const auto first = options.first();
      require(first->hasFocus(), "first edition has keyboard focus");
      const auto natural = dialog->size();
      dialog->resize(598, 335);
      require(dialog->size() == natural,
              "edition picker resisted small restore");
      dialog->resize(1272, 921);
      require(dialog->size() == natural,
              "edition picker resisted large restore");
      capture(dialog, "editions");
      auto area = dialog->findChild<QScrollArea *>();
      require(!area->verticalScrollBar()->maximum() ||
                  dialog->height() + 52 >=
                      dialog->screen()->availableGeometry().height(),
              "unnecessary scroll on edition cards");
      for (auto option : options) {
        require(option->isVisible() && !approval->isEnabled() &&
                    !option->accessibleName().isEmpty() &&
                    !option->accessibleDescription().isEmpty(),
                "no implicit edition");
        area->ensureWidgetVisible(option);
        auto point = option->rect().center();
        require(!option->childAt(point),
                "edition text does not intercept clicks");
        QTest::mouseClick(option, Qt::LeftButton, {}, point);
        QTest::qWait(40);
        require(s->popup == dialog && approval->isEnabled() &&
                    "edition-" + dialog->property("edition").toString() ==
                        option->property("key") &&
                    !s->working,
                "card only opens matching review");
        int visible = 0;
        for (auto digest : dialog->findChildren<QPlainTextEdit *>())
          if (digest->isVisible() &&
              digest->accessibleName() == "Expected SHA-256")
            visible++;
        require(visible == 1, "exactly one verification block");
        click(dialog, "Change edition");
        require(option->hasFocus() && !approval->isEnabled() &&
                    dialog->property("edition").toString().isEmpty(),
                "change clears the previous choice");
      }
      first->setFocus();
      QTest::keyClick(first, Qt::Key_Return);
      require(s->popup == dialog && !s->working, "Enter only reviews");
      qInfo() << "PASS direct edition cards, mouse, keyboard, change, separate "
                 "approval";
    }
    require(approval->isEnabled(), "chosen edition");
    capture(s->popup, "review");
    escape(s->popup);
    require(!s->popup, "abort review");
    reviewed = true;
    break;
  }
  if (qEnvironmentVariableIsSet("VERITY_EXPECT_REVIEW"))
    require(reviewed, "reviewable fixture");
  if (s->state.value("eligible").toInt() > 0) {
    click(s->compact, "batch");
    waitFor([&] { return !s->popup.isNull(); }, "batch review");
    capture(s->popup, "batch");
    escape(s->popup);
  }
  click(s->compact, "manager");
  require(!exposed() && s->manager && s->manager->isVisible(),
          "manager opened");
  QTest::qWait(45);
  auto space = s->manager->screen()->availableGeometry().size();
  require(space.width() >= s->manager->width() &&
              space.height() >= s->manager->height(),
          "initial manager outside usable screen");
  capture(s->manager, "initial-size");
  if (qEnvironmentVariableIsSet("VERITY_UI_CHOICES")) {
    for (auto page : {"Settings", "History", "About"}) {
      click(s->manager, QString("nav-") + page);
      capture(s->manager, QString("initial-") + page);
    }
    click(s->manager, "nav-Applications");
  }
  waitFor([&] { return s->manager->minimumWidth() <= ui::px(540); },
          "manager becomes freely resizable", 3000);
  s->manager->resize(900, 582);
  capture(s->manager, "manager");
  if (qEnvironmentVariableIsSet("VERITY_UI_CHOICES"))
    exerciseLayout(s, "dark");
  click(s->manager, "filter-Updates");
  require(s->filter == "Updates", "filters");
  click(s->manager, "filter-Current");
  click(s->manager, "filter-All");
  s->manager->resize(609, 450);
  capture(s->manager, "narrow");
  s->manager->resize(900, 582);
  QTest::qWait(40);
  click(s->manager, "nav-History");
  capture(s->manager, "history");
  click(s->manager, "nav-Settings");
  capture(s->manager, "settings");
  if (qEnvironmentVariableIsSet("VERITY_UI_CHOICES"))
    exerciseChoices(s);
  auto sc = s->manager->findChild<QScrollArea *>();
  if (sc) {
    sc->verticalScrollBar()->setValue(sc->verticalScrollBar()->maximum());
    capture(s->manager, "settings-end");
  }
  if (find(s->manager, "Dismiss message"))
    click(s->manager, "Dismiss message");
  click(s->manager, "nav-About");
  capture(s->manager, "about");
  auto credit = find(s->manager, "website");
  require(credit, "iruixos credit");
  auto a = QAccessible::queryAccessibleInterface(credit);
  require(a && a->role() == QAccessible::Link &&
              a->text(QAccessible::Description).contains("iruixos.com"),
          "accessible brand link");
  credit->setFocus(Qt::TabFocusReason);
  QTest::qWait(360);
  capture(s->manager, "about-focus");
  if (qEnvironmentVariableIsSet("VERITY_UI_LINK_TEST")) {
    require(QDir::homePath().startsWith("/tmp/verity-ui-") &&
                qEnvironmentVariable("VERITY_ISOLATED_LINKS") == "1" &&
                QFile::exists("/tmp/verity-link-stub"),
            "test root");
    QTest::keyClick(credit, Qt::Key_Return);
    waitFor([&] { return QFile::exists(QDir::homePath() + "/url.txt"); },
            "website handler");
  }
  for (auto document :
       QStringList{"Read the MIT License", "Read the changelog"}) {
    click(s->manager, document);
    require(s->popup, "offline document");
    auto content = s->popup->findChild<QPlainTextEdit *>();
    require(content && content->toPlainText().size() > 400,
            "document text available");
    capture(s->popup, document.contains("MIT") ? "license" : "changelog");
    click(s->popup, "Close");
  }
  click(s->manager, "nav-Applications");
  s->setting("theme", "Light");
  waitFor([&] { return !ui::isDark(); }, "light appearance");
  if (find(s->manager, "Dismiss message"))
    click(s->manager, "Dismiss message");
  capture(s->manager, "light");
  if (qEnvironmentVariableIsSet("VERITY_UI_CHOICES")) {
    exerciseLayout(s, "light");
    exerciseSpectrum(s);
  }
  s->manager->close();
  require(!s->manager->isVisible(), "manager closes to background");
  s->activate("compact");
  capture(s->compact, "light-panel");
  click(s->compact, "Quit Verity");
  require(s->popup, "quit confirms");
  capture(s->popup, "quit");
  escape(s->popup);
  require(!s->quitting, "quit cancelled");
  click(s->compact, "Quit Verity");
  click(s->popup, "Quit");
  require(s->quitting, "quit accepted");
  qInfo() << "Native UI checks passed";
}
