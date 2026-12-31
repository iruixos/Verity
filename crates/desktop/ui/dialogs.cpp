#include "shell.h"
#include <QCheckBox>
#include <QComboBox>
#include <QDateTime>
#include <QFile>
#include <QKeyEvent>
#include <QPlainTextEdit>
#include <QScreen>
#include <QScrollBar>
#include <QShortcut>
#include <QStackedWidget>

using namespace ui;

namespace {
class TransactionDialog final : public QDialog {
public:
  using QDialog::QDialog;
  // Hiding this window must never imply a cancellation after commit began.
  void reject() override { hide(); }
};

QPlainTextEdit *plain(const QString &text, const QString &name, int height) {
  auto edit = new QPlainTextEdit;
  edit->setAccessibleName(name);
  edit->setReadOnly(true);
  edit->setTabChangesFocus(true);
  edit->setWordWrapMode(QTextOption::WrapAtWordBoundaryOrAnywhere);
  edit->setPlainText(text);
  edit->setFixedHeight(px(height));
  return edit;
}
void field(QBoxLayout *layout, const QString &name, const QString &text) {
  if (text.isEmpty())
    return;
  auto l = line(nullptr, 0, 8);
  auto key = label(name, "small");
  key->ensurePolished();
  key->setMinimumWidth(
      px(qMax(103, key->fontMetrics().horizontalAdvance("Installation") + 12)));
  l->addWidget(key, 0, Qt::AlignTop);
  auto value = selectable(text, "strong");
  value->setAccessibleName(name + " " + text);
  l->addWidget(value, 1);
  layout->addLayout(l);
}
void heading(QBoxLayout *parent, const QString &name, const QString &title,
             const QString &subtitle) {
  auto top = line(nullptr, 0, 12);
  top->addWidget(art(name.toLower(), 40));
  auto words = column(nullptr, 0, 3);
  words->addWidget(label(title, "brand", true));
  words->addWidget(label(subtitle, "meta", true));
  top->addLayout(words, 1);
  parent->addLayout(top);
}
QVBoxLayout *card(QBoxLayout *l) {
  auto body = frame("card");
  l->addWidget(body);
  return column(body, 12, 7);
}
QVBoxLayout *detailsArea(QBoxLayout *l, const QString &name) {
  auto body = frame();
  auto sc = scroll(body);
  sc->setAccessibleName(name);
  l->addWidget(sc, 1);
  auto content = column(body, 0, 10);
  content->setAlignment(Qt::AlignTop);
  content->setContentsMargins(0, 0, 0, 2);
  return content;
}
// One real, focusable button per compatible build. All text and whitespace
// belong to the same hit target; selection only opens the review.
class EditionButton final : public LayoutButton {
public:
  explicit EditionButton(const QJsonObject &c) {
    setObjectName("edition");
    const auto name = val(c, "name");
    auto size = bytes(c["size"].toInteger());
    auto requirements = val(c, "requirements");
    setAccessibleName("Review " + name);
    setAccessibleDescription(size + ". " + requirements);
    stamp(this, "edition-" + val(c, "edition"));
    auto content = column(this, 12, 6);
    auto head = line(nullptr, 0, 8);
    head->addWidget(label(name, "strong", true), 1);
    head->addWidget(label(size, "small"));
    head->addWidget(symbol("arrow", 16, colors().accent));
    content->addLayout(head);
    content->addWidget(label(requirements, "meta", true));
    for (auto text : findChildren<QLabel *>())
      text->setAttribute(Qt::WA_TransparentForMouseEvents);
  }
};

void reviewCard(QBoxLayout *l, const QJsonObject &c) {
  auto info = card(l);
  auto row = line(nullptr, 0, 7);
  row->addWidget(art(val(c, "slug"), 26));
  row->addWidget(appHeading(val(c, "app"), "subtitle"));
  row->addWidget(
      label(val(c, "prior") + " → " + val(c, "next"), "accent", true), 1);
  row->addWidget(label(bytes(c["size"].toInteger()), "strong"));
  info->addLayout(row);
  field(info, "Source", val(c, "repo"));
  field(info, "Release", val(c, "tag") + " · " + val(c, "channel"));
  field(info, "Artifact", val(c, "name"));
  field(info, "Method", val(c, "method") + " · " + val(c, "edition"));
  if (c["migration"].isObject()) {
    const auto old = c["migration"].toObject();
    field(info, "Keep", val(old, "method") + " · " + val(old, "original"));
    for (auto path : old["profile"].toArray())
      field(info, "Reuse", path.toString());
  }
  field(info, "Destination", val(c, "destination"));
  if (c["gear"].toBool()) {
    field(info, "Launcher", val(c, "launcher"));
    info->addWidget(label(
        "Gear Lever will replace this copy, refresh its launcher "
        "and icon, and set the AppImage permissions to 0755. Verity keeps a "
        "private backup. Restore it through Gear Lever if needed.",
        "meta", true));
  }
  if (c["new"].toBool()) {
    field(info, "Launcher", val(c, "launcher"));
    field(info, "Icon", val(c, "icon"));
  }
  if (c["extract"].toBool())
    info->addWidget(
        label("This system will extract the AppImage temporarily at launch.",
              "meta", true));
  info->addWidget(label(val(c, "requirements"), "meta", true));
  info->addWidget(
      label(c["historical"].toBool()
                ? "Signed historical list verified · Expected SHA-256"
                : "Publisher signature verified · Expected SHA-256",
            "good", true));
  info->addWidget(plain(val(c, "digest"), "Expected SHA-256", 62));
  if (!val(c, "notes").isEmpty()) {
    info->addWidget(label("Release notes · plain text", "strong"));
    info->addWidget(plain(val(c, "notes"), "Release notes", 112));
  }
}
} // namespace

QDialog *Shell::dialog(QString title, int width) {
  auto d = working ? new TransactionDialog(parentWindow())
                   : new QDialog(parentWindow());
  styleWindow(d);
  d->setAttribute(Qt::WA_DeleteOnClose);
  d->setWindowTitle(title + " · Verity");
  d->setAccessibleName(title);
  d->setWindowModality(Qt::ApplicationModal);
  d->setWindowFlag(Qt::WindowContextHelpButtonHint, false);
  d->setWindowFlag(Qt::WindowMinimizeButtonHint, true);
  d->setProperty("suggestedWidth", width);
  connect(d, &QDialog::finished, this, [this, d] {
    if (popup == d)
      popup = nullptr;
  });
  popup = d;
  return d;
}
void Shell::present(QDialog *d) {
  d->setMinimumSize(0, 0);
  d->setMaximumSize(QWIDGETSIZE_MAX, QWIDGETSIZE_MAX);
  d->ensurePolished();
  d->layout()->activate();
  const auto room = (d->screen()->availableGeometry().size() - QSize(16, 50))
                        .expandedTo(QSize(320, 300));
  const int width =
      qMin(room.width(),
           px(qRound(d->property("suggestedWidth").toInt() * textScale())));
  int height = px(d->property("suggestedHeight").toInt());
  if (!height) {
    // sizeHint estimates long explanations at the widget's default width.
    // Measure wrapped text at the final dialog width instead.
    height = d->layout()->totalHeightForWidth(width);
    if (height <= 0)
      height = d->sizeHint().height();
  }
  d->resize(width, qMin(height, room.height()));
  const bool confirmation = d->property("confirmation").toBool();
  auto fit = [d, room, confirmation] {
    fitContents(d, room.height(), Fit::Dialog);
    if (confirmation)
      d->setFixedSize(d->size());
    else
      openingSize(d, d->minimumSizeHint().boundedTo(room));
  };
  fit();
  if (!d->isVisible())
    d->show();
  // A newly revealed edition or wrapped path can change height once
  // the scroll viewport and final font metrics are available.
  if (!confirmation)
    QTimer::singleShot(0, d, [d, fit] {
      if (d->isVisible()) {
        d->setMinimumSize(0, 0);
        d->setMaximumSize(QWIDGETSIZE_MAX, QWIDGETSIZE_MAX);
        fit();
      }
    });
}
void Shell::ask(const QString &title, const QString &explanation,
                const QString &confirm, ui::Callback fn) {
  if (popup)
    return;
  auto d = dialog(title, 410);
  d->setProperty("confirmation", true);
  auto l = column(d, 18, 14);
  auto top = line(nullptr, 0, 9);
  top->addWidget(art("verity", 32));
  top->addWidget(label(title, "brand", true), 1);
  l->addLayout(top);
  l->addWidget(label(explanation, "meta", true));
  auto row = line(nullptr, 0, 8);
  row->addStretch();
  auto back = button("Cancel", "", "", "Cancel", [d] { d->reject(); });
  row->addWidget(back);
  row->addWidget(button(confirm, "",
                        confirm == "Link settings" ? "primary" : "warning",
                        confirm, [d, fn] {
                          d->accept();
                          fn();
                        }));
  l->addLayout(row);
  present(d);
  back->setFocus();
}
void Shell::reviewLogin() {
  const auto review = state.value("loginReview").toObject();
  if (popup || working || review.isEmpty())
    return;
  auto d = dialog("Review start at login", 536);
  auto l = column(d, 16, 12);
  heading(l, "verity", "Start at login",
          "Use the running AppImage at sign-in or turn off automatic startup.");
  auto info = detailsArea(l, "Login shortcut changes");
  auto fields = card(info);
  field(fields, "Current target", val(review, "from"));
  field(fields, "This copy", val(state, "executable"));
  field(fields, "Shortcut", val(state, "loginFile"));
  info->addWidget(
      label("Turning off startup removes the login shortcut. Both choices "
            "keep your applications, menu entries and other settings.",
            "meta", true));
  auto actions = line(nullptr, 0, 8);
  actions->addWidget(button("Turn off", "", "quiet", "Turn off start at login",
                            [this, d, review] {
                              d->accept();
                              setting("disableReviewedLogin", review);
                            }));
  actions->addStretch();
  auto cancel = button("Cancel", "", "", "Cancel", [d] { d->reject(); });
  actions->addWidget(cancel);
  actions->addWidget(button("Use this copy", "", "primary",
                            "Confirm login shortcut change", [this, d, review] {
                              d->accept();
                              setting("useCurrentAtLogin", review);
                            }));
  l->addLayout(actions);
  present(d);
  cancel->setFocus();
}
void Shell::reviewShortcut(bool add) {
  if (popup)
    return;
  auto title = add ? "Add a Verity shortcut?" : "Remove the shortcut?";
  auto d = dialog(title, 498);
  d->setProperty("suggestedHeight", 370);
  auto l = column(d, 16, 14);
  heading(l, "verity", title,
          add ? "Add an application menu entry and icon for your account. Keep "
                "the AppImage at this location."
              : "Only Verity’s matching menu entry and icon will be removed. "
                "The AppImage and login settings stay in place.");
  auto info = detailsArea(l, "Application menu files");
  field(info, "AppImage", val(state, "executable"));
  field(info, "Launcher", val(state, "menuPath"));
  field(info, "Icon", val(state, "menuIcon"));
  auto row = line(nullptr, 0, 8);
  row->addStretch();
  auto back = button("Cancel", "", "", "Cancel", [d] { d->reject(); });
  row->addWidget(back);
  auto confirm = add ? "Add shortcut" : "Remove shortcut";
  row->addWidget(
      button(confirm, "", add ? "primary" : "warning", confirm, [this, d, add] {
        d->accept();
        setting("shortcut", add);
      }));
  l->addLayout(row);
  present(d);
  back->setFocus();
}
void Shell::readDocument(const QString &title, const QString &path) {
  if (popup)
    return;
  QFile source(path);
  if (!source.open(QIODevice::ReadOnly)) {
    message("Document unavailable.", true);
    return;
  }
  auto d = dialog(title, 570);
  auto l = column(d, 16, 12);
  l->addWidget(label(title, "brand"));
  auto text = plain(QString::fromUtf8(source.readAll()), title, 345);
  text->setMinimumHeight(100);
  text->setMaximumHeight(QWIDGETSIZE_MAX);
  l->addWidget(text, 1);
  d->setProperty("suggestedHeight", 460);
  l->addWidget(button("Close", "", "", "Close", [d] { d->accept(); }), 0,
               Qt::AlignRight);
  present(d);
}
void Shell::compareCopies(const QString &app) {
  if (popup)
    return;
  auto d = dialog("Compare copies", 644);
  d->setProperty("suggestedHeight", 588);
  auto root = column(d, 16, 12);
  heading(
      root, app.isEmpty() ? "verity" : app, "Compare copies",
      "Check the launcher and location before removing a copy. Tracking one "
      "copy affects Verity’s list, reminders and updates. All files stay in "
      "place.");
  auto body = detailsArea(root, "Installed copies");
  bool gear = false;
  for (auto value : state["copyGroups"].toArray()) {
    const auto group = value.toObject();
    const auto name = val(group, "app");
    if (!app.isEmpty() && name != app)
      continue;
    const auto copies = group["copies"].toArray();
    auto head = line(nullptr, 0, 8);
    head->addWidget(art(val(group, "slug"), 26));
    head->addWidget(label(name, "subtitle"), 1);
    if (group["selected"].toBool())
      head->addWidget(button("Track all copies", "", "quiet",
                             "Track all " + name + " copies", [this, d, name] {
                               d->accept();
                               setting("trackOnly", QJsonValue::Null, name);
                             }));
    body->addLayout(head);
    if (group["missing"].toBool())
      body->addWidget(label("The tracked copy is missing. Choose another copy "
                            "or track all copies.",
                            "warning", true));
    if (name == "Verity")
      body->addWidget(
          label("Only the running Verity AppImage can update and "
                "restart here. Quit Verity before switching copies.",
                "meta", true));
    if (group["identical"].toBool())
      body->addWidget(label("The verified application files are identical. "
                            "Compare their launchers and locations.",
                            "meta", true));
    if (const int n = group["menuCopy"].toInt(); n > 0)
      body->addWidget(
          label(QString("Only Copy %1 has a matching shortcut in your user "
                        "application menu. Check any pinned shortcuts too.")
                    .arg(n),
                "meta", true));
    for (auto value : copies) {
      auto copy = value.toObject();
      auto id = val(copy, "id");
      auto panel = card(body);
      auto summary = line(nullptr, 0, 8);
      summary->addWidget(label(QString("Copy %1 · %2")
                                   .arg(copy["copy"].toInt())
                                   .arg(val(copy, "local")),
                               "h", true),
                         1);
      if (copy["login"].toBool())
        summary->addWidget(label("Login shortcut", "badge"));
      if (copy["running"].toBool())
        summary->addWidget(label("Running", "good"));
      if (copy["selected"].toBool())
        summary->addWidget(label("Tracked", "badge"));
      panel->addLayout(summary);
      auto edition = val(copy, "edition");
      field(panel, "Installation",
            val(copy, "method") +
                (edition.isEmpty() ? QString() : " · " + edition));
      field(panel, "Location", val(copy, "location"));
      auto entries = copy["launchers"].toArray();
      for (auto entry : entries)
        field(panel, "Launcher", entry.toString());
      if (entries.isEmpty())
        field(panel, "Launcher", "No matching user shortcut found");
      if (name == "Verity" && copy["running"].toBool() &&
          state.value("loginReview").isObject() && !working) {
        panel->addWidget(button("Review start at login…", "", "",
                                "Review start at login",
                                [this, d] {
                                  d->accept();
                                  reviewLogin();
                                }),
                         0, Qt::AlignLeft);
      }
      if (copy["gear"].toBool()) {
        gear = true;
        if (entries.isEmpty())
          panel->addWidget(
              label("Gear Lever has a record for this file. Check the exact "
                    "path in Gear Lever before removing it.",
                    "warning", true));
      }
      field(panel, "Detection", val(copy, "confidence"));
      auto actions = line(nullptr, 0, 6);
      if (copy["reveal"].toBool())
        actions->addWidget(button("Open folder", "folder", "quiet",
                                  "Open folder for " + val(copy, "location"),
                                  [this, id] { command("reveal", id); }));
      actions->addStretch();
      if (copy["selectable"].toBool() && !copy["selected"].toBool()) {
        auto select = button(
            name == "Verity" ? "Track running copy" : "Track only this copy",
            "", "", "Track only " + val(copy, "location"), [this, d, name, id] {
              d->accept();
              setting("trackOnly", id, name);
            });
        stamp(select, "track-" + id);
        actions->addWidget(select);
      }
      panel->addLayout(actions);
    }
  }
  body->addWidget(label(
      "To remove an installation, use its original manager. Check the paths, "
      "close the app and keep shared settings and data. Then rescan.",
      "meta", true));
  auto controls = line(nullptr, 0, 6);
  if (gear)
    controls->addWidget(button("Gear Lever", "external", "quiet",
                               "Open Gear Lever",
                               [this] { command("openGearLever"); }));
  controls->addStretch();
  controls->addWidget(
      button("Rescan", "refresh", "quiet", "Rescan installations", [this, d] {
        d->accept();
        command("rescan");
      }));
  controls->addWidget(button("Close", "", "", "Close", [d] { d->reject(); }));
  root->addLayout(controls);
  present(d);
}

void Shell::viewDetails(const QJsonObject &r) {
  if (popup)
    return;
  auto app = val(r, "app");
  auto d = dialog(app + " details", 534);
  d->setProperty("suggestedHeight", 630);
  auto l = column(d, 16, 13);
  heading(l, app, app,
          val(r, "status") + " · " + val(r, "channel") + " channel");
  auto body = detailsArea(l, "Release and installation details");
  auto info = card(body);
  field(info, "Installed", val(r, "local"));
  if (r["show"].toBool())
    field(info, "Activity",
          r["running"].toBool() ? "Running" : "Another copy is running");
  if (r["installed"].toBool())
    field(info, "Method", val(r, "method"));
  field(info, "Location", val(r, "location"));
  if (r["canUninstall"].toBool()) {
    auto remove = line(nullptr, 0, 8);
    const bool running = r["show"].toBool();
    remove->addWidget(
        label(running ? "Close " + app + " and its tray process to uninstall."
                      : "Review files and settings before removing this copy.",
              "small", true),
        1);
    auto action = button("Uninstall…", "", "warning",
                         "Review uninstall of " + app, [this, d, r] {
                           d->accept();
                           command("reviewUninstall", val(r, "id"));
                         });
    action->setEnabled(!working && !running);
    remove->addWidget(action);
    info->addLayout(remove);
  } else if (r["installed"].toBool() && !val(r, "uninstallHelp").isEmpty()) {
    info->addWidget(label(val(r, "uninstallHelp"), "small", true));
  }
  if (r["options"].isObject()) {
    info->addWidget(button("Installation options…", "cube", "quiet",
                           "Installation options for " + app,
                           [this, d, r] {
                             d->accept();
                             installationOptions(r);
                           }),
                    0, Qt::AlignLeft);
  }
  if (r["copies"].toInt() > 1) {
    info->addWidget(button("Compare copies", "folder", "quiet",
                           "Compare " + app + " copies",
                           [this, d, app] {
                             d->accept();
                             compareCopies(app);
                           }),
                    0, Qt::AlignLeft);
  }
  if (r["gear"].toBool()) {
    info->addWidget(button("Open Gear Lever", "external", "quiet",
                           "Open Gear Lever",
                           [this, d] {
                             d->accept();
                             command("openGearLever");
                           }),
                    0, Qt::AlignLeft);
  }
  if (r["unlinked"].toBool() && r["reveal"].toBool()) {
    info->addWidget(button("Open folder", "folder", "quiet",
                           "Open folder for " + val(r, "location"),
                           [this, r] { command("reveal", val(r, "id")); }),
                    0, Qt::AlignLeft);
    info->addWidget(label(
        "To restore the integration, open the AppImage with Gear Lever, review "
        "its menu entry and rescan. Check any login shortcut as well.",
        "meta", true));
  }
  if (r["installed"].toBool())
    field(info, "Architecture", val(r, "architecture"));
  field(info, "Detection", val(r, "confidence"));
  if (r["manual"].toBool())
    field(info, "Selection", "Location supplied in Settings");
  if (r["watch"].toBool()) {
    auto versions = r["versions"].toArray();
    info->addWidget(frame("divider"));
    if (!versions.isEmpty()) {
      auto row = line(nullptr, 0, 6);
      auto version = choice();
      version->setAccessibleName("Choose a version of " + app);
      version->setSizeAdjustPolicy(
          QComboBox::AdjustToMinimumContentsLengthWithIcon);
      version->setMinimumContentsLength(10);
      version->addItem("Choose version…");
      for (auto item : versions) {
        auto v = item.toObject();
        auto suffix = v["historical"].toBool() ? " · No updater"
                      : v["preview"].toBool()  ? " · Preview"
                                               : " · Stable";
        version->addItem(val(v, "label") + suffix, val(v, "digest"));
      }
      auto review =
          button("Review…", "", "", "Review selected version of " + app,
                 [this, d, version, r] {
                   if (version->currentIndex() <= 0)
                     return;
                   auto digest = version->currentData().toString();
                   d->accept();
                   send({{"cmd", "pick"},
                         {"id", val(r, "id")},
                         {"prior", val(r, "prior")},
                         {"digest", digest}});
                 });
      review->setEnabled(false);
      connect(version, &QComboBox::currentIndexChanged, review,
              [review](int index) { review->setEnabled(index > 0); });
      row->addWidget(version, 1);
      row->addWidget(review);
      info->addLayout(row);
      info->addWidget(label(
          "Signed versions for this edition. Verity checks GitHub before "
          "review. Your selection stays on hold until you resume updates.",
          "meta", true));
    } else if (r["show"].toBool()) {
      info->addWidget(label("Close " + app + " to review available versions.",
                            "meta", true));
    } else {
      info->addWidget(label("No other verified versions are compatible with "
                            "this copy and channel.",
                            "meta", true));
    }
    if (!r["historical"].toBool() && !r["cooperates"].toBool())
      info->addWidget(
          label("This version has independent update settings. Verity can hold "
                "it here. Check its own updater before changing versions.",
                "meta", true));
  }
  info->addWidget(frame("divider"));
  field(info, "Available", val(r, "latest", "Unknown"));
  field(info, "Release tag", val(r, "tag"));
  auto published = QDateTime::fromString(val(r, "published"), Qt::ISODate);
  if (published.isValid())
    field(info, "Published", when(published.toSecsSinceEpoch()));
  field(info, "Last checked", when(r["checked"].toInteger()));
  field(info, "Source", val(r, "source"));
  auto verified = r["signed"].toBool();
  if (!val(r, "tag").isEmpty()) {
    info->addWidget(label(verified ? "Publisher signature verified"
                                   : "No verified installer",
                          verified ? "good" : "warning"));
    for (auto a : r["assets"].toArray())
      info->addWidget(label(a.toString(), "meta", true));
  }
  if (r["canHold"].toBool()) {
    bool held = r["held"].toBool();
    auto control = line(nullptr, 0, 6);
    control->addWidget(label(r["linked"].toBool() && r["cooperates"].toBool()
                                 ? "Shared with this AppImage"
                                 : "Version choice in Verity",
                             "meta", true),
                       1);
    control->addWidget(button(
        held ? "Resume updates" : "Keep this version", "", "",
        held ? "Resume updates for " + app : "Keep this version of " + app,
        [this, d, app, r, held] {
          d->accept();
          setting("hold", QJsonObject{{"id", val(r, "id")}, {"enabled", !held}},
                  app);
        }));
    body->addLayout(control);
  }
  auto why = val(r, "reason");
  body->addWidget(label(why, !r["fresh"].toBool() ? "warning" : "h", true));
  if (!val(r, "verification").isEmpty() && val(r, "verification") != why)
    body->addWidget(label(val(r, "verification"), "warning", true));
  if (!val(r, "notes").isEmpty()) {
    body->addWidget(label("Release notes · plain text", "h"));
    body->addWidget(plain(val(r, "notes"), "Release notes", 158));
  }
  auto actions = line(nullptr, 0, 6);
  actions->addWidget(button(
      "GitHub", "external", "quiet", "Visit official " + app + " releases",
      [this, app] { send({{"cmd", "release"}, {"app", app}}); }));
  actions->addWidget(button("Rescan", "refresh", "quiet",
                            "Re-detect local applications", [this, d] {
                              d->accept();
                              command("rescan");
                            }));
  actions->addStretch();
  actions->addWidget(button("Close", "", "", "Close", [d] { d->reject(); }));
  if (r["canInstall"].toBool() || r["canUpdate"].toBool()) {
    auto b =
        button("Review", "arrow", "primary", "Review " + app, [this, d, r] {
          d->accept();
          command("review", val(r, "id"));
        });
    b->setEnabled(!working && !state.value("checking").toBool() &&
                  !state.value("rateLimited").toBool());
    actions->addWidget(b);
  }
  l->addLayout(actions);
  present(d);
}

void Shell::installationOptions(const QJsonObject &r) {
  if (working || popup || !r["options"].isObject())
    return;
  const auto options = r["options"].toObject();
  const auto app = val(r, "app"), method = val(r, "method"), id = val(r, "id");
  const auto managed = val(options, "managed");
  const bool installed = !managed.isEmpty(),
             remove = options["canRemove"].toBool();
  const auto profile = options["profile"].toArray();
  auto d = dialog("Installation options", 536);
  d->setProperty("suggestedHeight", 510);
  auto l = column(d, 16, 12);
  heading(l, app, app, "Installation options");
  auto body = detailsArea(l, "Installation methods");
  auto original = card(body);
  original->addWidget(label("Keep using " + method, "h", true));
  field(original, "Current copy", val(r, "location"));
  original->addWidget(label(val(options, "keep"), "meta", true));
  auto next = card(body);
  next->addWidget(
      label(installed ? "Verity copy · " + managed : "Install with Verity", "h",
            true));
  const bool ready = options["ready"].toBool() && !r["show"].toBool();
  if (profile.isEmpty()) {
    next->addWidget(
        label(val(options, "profileError",
                  "Keep the current method to protect your settings."),
              "meta", true));
  } else {
    field(next, installed ? "Installed" : "Destination",
          val(options, "target"));
    next->addWidget(label("Both copies use the same profile. Your preferences "
                          "and data stay in place.",
                          "meta", true));
    for (auto path : profile)
      next->addWidget(label(path.toString(), "small", true));
    if (!installed)
      next->addWidget(label(
          "Verity will verify a compatible release and add its own launcher. "
          "The original stays installed until you separately review removal.",
          "meta", true));
    else
      next->addWidget(label(
          "Open the Verity copy first. Check your preferences and save any "
          "login setting from that copy before removing the original.",
          "meta", true));
    if (r["show"].toBool())
      next->addWidget(
          label("Close " + app + " and reopen these options to continue.",
                "warning", true));
    else if (!ready)
      next->addWidget(label(val(options, "constraint"), "warning", true));
    else if (!installed && !r["fresh"].toBool())
      next->addWidget(
          label("Use Check now to refresh releases before migrating.",
                "warning", true));
    else if (installed && !remove)
      next->addWidget(label(
          r["unlinked"].toBool()
              ? "Gear Lever has no matching launcher. Review the file and its "
                "ownership before removing it manually. Rescan when finished."
              : "Uninstall the old copy through its original manager. Keep the "
                "user data, then rescan.",
          "warning", true));
    if (installed && !remove && r["gear"].toBool())
      next->addWidget(button("Open Gear Lever", "external", "quiet",
                             "Open Gear Lever",
                             [this] { command("openGearLever"); }),
                      0, Qt::AlignLeft);
    else if (installed && !remove && r["reveal"].toBool())
      next->addWidget(button("Open folder", "folder", "quiet",
                             "Open original folder",
                             [this, id] { command("reveal", id); }),
                      0, Qt::AlignLeft);
  }
  auto actions = line(nullptr, 0, 8);
  auto keep = button(installed ? "Keep both" : "Keep current method", "", "",
                     "Keep the current installation", [d] { d->accept(); });
  actions->addWidget(keep);
  actions->addStretch();
  if (!profile.isEmpty() && (remove || !installed)) {
    const bool check = !installed && !r["fresh"].toBool();
    auto action =
        button(check       ? "Check now"
               : installed ? "Review removal…"
                           : "Install with Verity…",
               check       ? "refresh"
               : installed ? "folder"
                           : "download",
               installed ? "" : "primary",
               check       ? "Check now"
               : installed ? "Review removal of the previous copy"
                           : "Review migration to Verity",
               [this, d, id, installed, check] {
                 d->accept();
                 if (check)
                   command("check");
                 else
                   command(installed ? "reviewRemoval" : "migrate", id);
               });
    action->setEnabled(ready && !state["checking"].toBool());
    actions->addWidget(action);
  } else if (installed) {
    actions->addWidget(
        button("Rescan", "refresh", "", "Rescan installations", [this, d] {
          d->accept();
          command("rescan");
        }));
  }
  l->addLayout(actions);
  present(d);
  keep->setFocus();
}

void Shell::reviewRemoval(const QJsonObject &obj) {
  const auto token = obj["token"];
  auto dismiss = [this, token] {
    send({{"cmd", "dismiss"}, {"token", token}});
  };
  if (working || popup || quitting) {
    dismiss();
    return;
  }
  const bool gear = obj["gear"].toBool();
  auto d = dialog("Review removal", 551);
  connect(d, &QDialog::rejected, this, dismiss);
  d->setProperty("suggestedHeight", 594);
  auto l = column(d, 16, 12);
  const auto app = val(obj, "app");
  heading(l, app, "Remove previous copy?", app + " · " + val(obj, "method"));
  auto body = detailsArea(l, "Review installation removal");
  auto keep = card(body);
  keep->addWidget(
      label("Keep Verity’s copy · " + val(obj, "kept"), "good", true));
  keep->addWidget(label(val(obj, "destination"), "strong", true));
  keep->addWidget(
      label("Your application settings and data stay in place.", "meta", true));
  auto old = card(body);
  old->addWidget(label(
      "Remove " + val(obj, "prior") + " · " + val(obj, "method"), "h", true));
  field(old, "Previous copy", val(obj, "source"));
  if (gear) {
    field(old, "Launcher", val(obj, "launcher"));
    field(old, "Icon", val(obj, "icon"));
  }
  old->addWidget(
      label(gear ? "Gear Lever will remove its entry, launcher, icon and "
                   "update preferences. If trash is unavailable it may delete "
                   "the original file. Verity first saves a verified backup."
                 : "Verity will move only this AppImage to a private, "
                   "non-executable backup. You can restore the file manually.",
            "warning", true));
  field(old, "Backup", val(obj, "backup"));
  auto ack = new QCheckBox("I checked the new copy and its login settings.", d);
  l->addWidget(ack);
  auto actions = line(nullptr, 0, 8);
  auto cancel =
      button("Keep both", "", "", "Cancel removal", [d] { d->reject(); });
  auto approve =
      button("Remove previous copy", "", "warning",
             "Confirm removal of the previous copy", [this, d, token, ack] {
               if (!ack->isChecked() ||
                   !send({{"cmd", "removePrevious"}, {"token", token}}))
                 return;
               d->accept();
               working = true;
               canCancel = false;
               updateTray();
               refreshViews();
               showProgress({{"phase", "Verifying both copies…"},
                             {"cancellable", false}});
             });
  approve->setEnabled(false);
  connect(ack, &QCheckBox::toggled, approve, &QWidget::setEnabled);
  actions->addWidget(cancel);
  actions->addStretch();
  actions->addWidget(approve);
  l->addLayout(actions);
  present(d);
  cancel->setFocus();
}

void Shell::reviewFiles(const QJsonObject &obj) {
  const auto token = obj["token"];
  auto dismiss = [this, token] {
    send({{"cmd", "dismiss"}, {"token", token}});
  };
  if (working || popup || quitting) {
    dismiss();
    return;
  }
  const auto app = val(obj, "app");
  const bool restore = val(obj, "kind") == "restore";
  const bool gear = obj["gear"].toBool();
  const QString action = restore ? "Restore" : "Uninstall";
  auto d = dialog(action + " " + app, 610);
  connect(d, &QDialog::rejected, this, dismiss);
  d->setProperty("suggestedHeight", 576);
  auto l = column(d, 16, 12);
  heading(l, app, action + " " + app + "?",
          val(obj, "version") + " · " + val(obj, "method"));
  auto body = detailsArea(l, action + " review");
  if (obj["copies"].toInt() > (restore ? 0 : 1))
    body->addWidget(label(
        "Other copies are installed. Only the files listed here will change.",
        "warning", true));

  const auto files = obj["files"].toArray();
  const auto profile = obj["profile"].toArray();
  auto contents = card(body);
  contents->addWidget(label(restore ? "Restore to the original locations"
                            : gear  ? "Remove through Gear Lever"
                                    : "Move to a private backup",
                            "h", true));
  auto addFiles = [](QBoxLayout *dest, const QJsonArray &items) {
    for (const auto &item : items) {
      const auto file = item.toObject();
      field(dest, val(file, "role"), val(file, "path"));
    }
  };
  addFiles(contents, files);
  if (gear) {
    field(contents, "Menu shortcut", val(obj, "launcher"));
    field(contents, "Menu icon", val(obj, "icon"));
    contents->addWidget(
        label("Verity will save the AppImage first. Gear Lever will remove its "
              "entry, shortcuts, icon and update preferences. It may delete "
              "the original if the trash is unavailable.",
              "warning", true));
  }

  auto ack = new QCheckBox("I’ve reviewed these files.", d);
  stamp(ack, "file-review-confirm");
  QCheckBox *keep = nullptr;
  if (!restore) {
    auto data = card(body);
    if (!profile.isEmpty()) {
      keep = new QCheckBox("Keep settings and data", d);
      keep->setChecked(true);
      stamp(keep, "keep-profile");
      data->addWidget(keep);
      auto hint =
          label("These files will stay in place for the next installation.",
                "meta", true);
      data->addWidget(hint);
      addFiles(data, profile);
      connect(keep, &QCheckBox::toggled, hint, [hint, ack](bool checked) {
        ack->setChecked(false);
        hint->setText(
            checked
                ? "These files will stay in place for the next installation."
                : "These files will move into the backup. Other files stay in "
                  "place.");
      });
    } else {
      data->addWidget(label("Keep settings and data", "strong"));
      data->addWidget(label(val(obj, "locked"), "meta", true));
    }
    data->addWidget(
        label("Verity keeps your update choices and history.", "small", true));
  }
  auto recovery = card(body);
  field(recovery, "Backup", val(obj, "backup"));
  auto payloadSize = [](const QJsonArray &parts) {
    qint64 size = 0;
    for (const auto &part : parts)
      size += part.toObject()["size"].toInteger();
    return size;
  };
  auto sizeLabel = label("", "small", true);
  auto updateSize = [sizeLabel, required = payloadSize(files),
                     optional = payloadSize(profile)](bool keepData) {
    sizeLabel->setText("Backup size · " +
                       bytes(required + (keepData ? 0 : optional)));
  };
  updateSize(true);
  if (keep)
    connect(keep, &QCheckBox::toggled, sizeLabel, updateSize);
  recovery->addWidget(sizeLabel);
  recovery->addWidget(label(
      restore ? "Verity will verify the backup again and move the files back. "
                "Existing files are never overwritten."
      : gear  ? "Find the saved AppImage in History → Backups. Use Gear Lever "
                "to integrate it again."
              : "Restore from History → Backups. The backup still uses disk "
                "space and stays there until restored or removed manually.",
      "meta", true));
  l->addWidget(ack);
  auto actions = line(nullptr, 0, 8);
  auto cancel = button("Cancel", "", "", "Cancel " + action.toLower(),
                       [d] { d->reject(); });
  auto approve =
      button(action, "", restore ? "primary" : "warning",
             "Confirm " + action.toLower() + " of " + app,
             [this, d, ack, keep, token, restore, action, app] {
               QJsonObject request{{"cmd", action.toLower()}, {"token", token}};
               if (!restore)
                 request["archive_profile"] = keep && !keep->isChecked();
               if (!ack->isChecked() || !send(request))
                 return;
               d->accept();
               working = true;
               canCancel = false;
               updateTray();
               refreshViews();
               showProgress({{"title", action + " progress"},
                             {"app", app},
                             {"phase", restore ? "Verifying backup…"
                                               : "Verifying installation…"},
                             {"cancellable", false}});
             });
  approve->setEnabled(false);
  connect(ack, &QCheckBox::toggled, approve, &QWidget::setEnabled);
  actions->addWidget(cancel);
  actions->addStretch();
  actions->addWidget(approve);
  l->addLayout(actions);
  present(d);
  cancel->setFocus();
}

void Shell::showBackups(const QJsonObject &obj) {
  if (popup || working || quitting)
    return;
  auto entries = obj["entries"].toArray();
  const bool skipped = obj["skipped"].toInt() > 0;
  auto d = dialog("Uninstall backups", 580);
  auto l = column(d, 16, 12);
  heading(l, "verity", "Uninstall backups",
          "Clearing history leaves these files in place.");
  if (entries.isEmpty() && !skipped) {
    l->addWidget(
        label("There are no uninstall backups on this device.", "meta", true));
  } else {
    d->setProperty("suggestedHeight", 450);
    auto body = detailsArea(l, "Available uninstall backups");
    if (skipped)
      body->addWidget(label("Some records could not be listed. Open the "
                            "backups folder to inspect them.",
                            "warning", true));
    for (const auto &v : entries) {
      auto entry = v.toObject();
      const auto id = val(entry, "id"), app = val(entry, "app");
      const bool gear = entry["gear"].toBool(),
                 complete = entry["complete"].toBool();
      auto details = card(body);
      auto top = line(nullptr, 0, 8);
      top->addWidget(art(app.toLower(), 28));
      top->addWidget(label(app + " · " + val(entry, "version"), "h", true), 1);
      top->addWidget(label(when(entry["at"].toInteger()), "small", true));
      details->addLayout(top);
      field(details, "Original", val(entry, "original"));
      field(details, "Backup size", bytes(entry["size"].toInteger()));
      details->addWidget(label(
          !complete
              ? "Some files are missing. Check the original and backup folders."
          : gear ? "Use Gear Lever to integrate the saved AppImage again."
          : entry["data"].toBool() ? "Includes settings or application data."
                                   : "Settings and data were kept in place.",
          complete ? "meta" : "warning", true));
      auto actions = line(nullptr, 0, 6);
      actions->addWidget(button("Open folder", "folder", "quiet",
                                "Open " + app + " backup folder",
                                [this, id] { command("openBackup", id); }));
      actions->addStretch();
      if (complete)
        actions->addWidget(
            button(gear ? "Gear Lever" : "Restore…", gear ? "external" : "",
                   gear ? "" : "primary",
                   gear ? "Open Gear Lever" : "Review restore of " + app,
                   [this, d, id, gear] {
                     d->accept();
                     if (gear)
                       command("openGearLever");
                     else
                       command("reviewRestore", id);
                   }));
      details->addLayout(actions);
    }
  }
  auto actions = line(nullptr, 0, 6);
  if (!entries.isEmpty() || skipped)
    actions->addWidget(button("All backups", "folder", "quiet",
                              "Open all backups in the file manager", [this] {
                                send({{"cmd", "openBackup"}, {"id", ""}});
                              }));
  actions->addStretch();
  actions->addWidget(
      button("Close", "", "", "Close backups", [d] { d->reject(); }));
  l->addLayout(actions);
  present(d);
}

void Shell::review(const QJsonObject &obj) {
  auto token = obj["token"];
  auto choices = obj["choices"].toArray();
  auto dismiss = [this, token] {
    send({{"cmd", "dismiss"}, {"token", token}});
  };
  if (popup || working || quitting || choices.isEmpty()) {
    dismiss();
    return;
  }
  bool batch = obj["batch"].toBool(), choose = !batch && choices.size() > 1;
  auto first = choices.first().toObject();
  bool install = first["new"].toBool(),
       migration = first["migration"].isObject();
  bool selected = first["selected"].toBool(),
       older = first["downgrade"].toBool();
  const bool restart = val(choices.last().toObject(), "app") == "Verity";
  auto title = batch       ? QString("Review %1 update%2")
                                 .arg(choices.size())
                                 .arg(choices.size() == 1 ? "" : "s")
               : restart   ? "Review Verity update"
               : older     ? "Review downgrade"
               : selected  ? "Review version change"
               : migration ? "Review migration"
               : install   ? "Review installation"
                           : "Review update";
  auto d = dialog(title, 545);
  connect(d, &QDialog::rejected, this, dismiss);
  d->setProperty("suggestedHeight", restart              ? 760
                                    : choose || selected ? 690
                                                         : 650);
  auto l = column(d, 16, 12);
  heading(l, batch ? "verity" : val(first, "app"), title,
          restart && choices.size() > 1
              ? "Close the other apps first. Verity updates last, then reopens "
                "the application manager."
          : restart   ? "Verity will close after verification and reopen the "
                        "application manager with your current settings."
          : migration ? "Reuse the current settings. Removal of the original "
                        "copy requires separate approval."
          : install
              ? "New installation for this user. Existing files are never "
                "overwritten."
              : "Close the listed apps. Verity keeps the previous image "
                "for recovery.");
  d->setProperty("edition", choose ? QString() : val(first, "edition"));
  auto sc = frame();
  auto main = column(sc, 0, 10);
  auto body = scroll(sc);
  body->setAccessibleName("Reviewed files");
  main->setContentsMargins(0, 0, 3, 2);
  l->addWidget(body, 1);
  auto proceed =
      new QCheckBox("Continue with remaining updates after a failure", d);
  proceed->setVisible(batch && choices.size() > 1);
  if (batch) {
    qint64 size = 0;
    for (auto item : choices)
      size += item.toObject()["size"].toInteger();
    main->addWidget(
        label("Total download · " + bytes(size) + " · One update at a time",
              "strong"));
    if (!obj["excluded"].toArray().isEmpty()) {
      main->addWidget(label("Requires separate attention", "warning"));
      for (auto item : obj["excluded"].toArray())
        main->addWidget(label(item.toString(), "meta", true));
    }
    l->addWidget(proceed);
  }
  QCheckBox *ack = nullptr;
  if (selected) {
    main->addWidget(
        label(older ? "Back up your settings and data. Older versions may be "
                      "missing security fixes or may not open newer data. "
                      "Verity only replaces this AppImage."
                    : "Back up your settings and data. This choice holds the "
                      "selected version until you resume updates.",
              "warning", true));
    if (first["historical"].toBool())
      main->addWidget(
          label("This version has no built-in updater. Use Verity to resume "
                "updates or switch back. It cannot read your update choices.",
                "strong", true));
    else if (!first["cooperates"].toBool())
      main->addWidget(label("This version has its own updater. Its update "
                            "preferences are independent of Verity.",
                            "strong", true));
    if (val(first, "channel") == "Stable")
      main->addWidget(label(
          "Linked clients will follow Stable when you resume.", "meta", true));
    ack = new QCheckBox(older ? "I understand the risks and want to downgrade"
                              : "Keep this version until I resume updates",
                        d);
    ack->setAccessibleName("Acknowledge version change");
    l->addWidget(ack);
  }
  auto check = line(nullptr, 0, 8);
  check->addWidget(symbol("shield", 18, colors().good));
  check->addWidget(
      label(restart
                ? "If the new version exits before startup finishes, Verity "
                  "will try to restore and reopen the verified backup."
                : "Verity will recheck the release, verify the download and "
                  "confirm "
                  "the installed version. No administrator access is needed.",
            "meta", true),
      1);
  l->addLayout(check);
  auto actions = line(nullptr, 0, 8);
  actions->addStretch();
  auto back = button("Cancel", "", "", "Cancel review", [d] { d->reject(); });
  actions->addWidget(back);
  auto approve =
      button(restart ? (batch && choices.size() > 1 ? "Update all and restart"
                                                    : "Update and restart")
             : older ? "Downgrade"
             : selected ? "Switch version"
             : install  ? "Install"
             : batch    ? "Update all"
                        : "Update",
             "download", "primary",
             restart    ? "Update and restart Verity"
             : selected ? "Confirm version change"
             : install  ? "Confirm installation"
                        : "Confirm update",
             [this, d, token, first, proceed, ack, restart] {
               if (ack && !ack->isChecked())
                 return;
               auto edition = d->property("edition").toString();
               if (edition.isEmpty())
                 return;
               auto cmd = QJsonObject{{"cmd", "confirm"},
                                      {"token", token},
                                      {"edition", edition},
                                      {"restart", restart},
                                      {"proceed", proceed->isChecked()}};
               if (ack)
                 cmd = QJsonObject{{"cmd", "switch"},
                                   {"token", token},
                                   {"digest", val(first, "digest")}};
               if (!send(cmd))
                 return;
               d->accept();
               working = true;
               canCancel = true;
               updateTray();
               refreshViews();
               showProgress({{"phase", "Preparing…"}, {"cancellable", true}});
             });
  approve->setEnabled(!choose && !selected);
  if (ack)
    connect(ack, &QCheckBox::toggled, approve, &QWidget::setEnabled);
  actions->addWidget(approve);
  l->addLayout(actions);
  QList<EditionButton *> buttons;
  if (choose) {
    auto intro = frame();
    auto tips = column(intro, 0, 10);
    tips->addWidget(label(
        "Choose a build to review its destination and verification details.",
        "h", true));
    main->addWidget(intro);
    auto change =
        button("Change edition", "", "quiet", "Change edition", [] {});
    change->hide();
    actions->insertWidget(0, change);
    QList<QWidget *> cards;
    for (auto item : choices) {
      auto option = new EditionButton(item.toObject());
      buttons << option;
      tips->addWidget(option);
      auto block = frame();
      reviewCard(column(block), item.toObject());
      block->hide();
      main->addWidget(block);
      cards << block;
    }
    for (int i = 0; i < buttons.size(); ++i) {
      auto option = buttons.at(i);
      connect(option, &QPushButton::clicked, d, [=, this] {
        const auto edition = val(choices.at(i).toObject(), "edition");
        d->setProperty("edition", edition);
        intro->hide();
        cards.at(i)->show();
        change->show();
        approve->setEnabled(!edition.isEmpty() && (!ack || ack->isChecked()));
        present(d);
        change->setFocus();
        body->verticalScrollBar()->setValue(0);
      });
    }
    connect(change, &QPushButton::clicked, d, [=, this] {
      const auto edition = d->property("edition").toString();
      d->setProperty("edition", QString());
      approve->setEnabled(false);
      if (ack)
        ack->setChecked(false);
      change->hide();
      for (auto block : cards)
        block->hide();
      intro->show();
      present(d);
      for (auto option : buttons)
        if (option->property("key") == "edition-" + edition) {
          option->setFocus();
          body->ensureWidgetVisible(option);
        }
    });
  } else {
    for (auto c : choices)
      reviewCard(main, c.toObject());
  }
  main->addStretch();
  present(d);
  if (!buttons.isEmpty())
    buttons.first()->setFocus();
  else
    back->setFocus();
}

void Shell::showProgress(const QJsonObject &obj) {
  if (!progress || !popup) {
    auto d = dialog(val(obj, "title", "Installation progress"), 448);
    auto l = column(d, 18, 15);
    auto row = line(nullptr, 0, 12);
    row->addWidget(art("verity", 34));
    stage = label("Preparing…", "h", true);
    row->addWidget(stage, 1);
    l->addLayout(row);
    progress = new QProgressBar;
    progress->setTextVisible(false);
    progress->setAccessibleName(val(obj, "title", "Download progress"));
    l->addWidget(progress);
    auto actions = line(nullptr, 0, 8);
    actions->addStretch();
    actions->addWidget(button("Hide", "", "", "Hide progress and keep working",
                              [d] { d->hide(); }));
    cancel =
        button("Cancel", "", "warning", "Cancel before installation", [this] {
          if (canCancel) {
            command("cancel");
            cancel->setEnabled(false);
            cancel->setText("Cancelling…");
          }
        });
    actions->addWidget(cancel);
    l->addLayout(actions);
    d->setProperty("suggestedHeight", 178);
    present(d);
  }
  canCancel = obj["cancellable"].toBool();
  cancel->setEnabled(canCancel && cancel->text() == "Cancel");
  QString app = val(obj, "app"), phase = val(obj, "phase");
  if (!app.isEmpty())
    app += " · ";
  auto total = obj["total"].toInteger(), done = obj["bytes"].toInteger();
  QString status = app + phase;
  if (obj["count"].toInt() > 1)
    status = QString("%1 of %2 · ")
                 .arg(obj["index"].toInt())
                 .arg(obj["count"].toInt()) +
             status;
  if (phase == "Downloading" && total > 0) {
    int ratio = int(done * 1000 / total);
    status += "\n" + bytes(done) + " of " + bytes(total) +
              QString(" · %1%").arg(ratio / 10);
    progress->setRange(0, 1000);
    progress->setValue(ratio);
  } else
    progress->setRange(0, 0);
  stage->setText(status);
  progress->setAccessibleDescription(status);
}
void Shell::complete(const QJsonObject &obj) {
  if (stopPrompt)
    stopPrompt->reject();
  if (popup)
    popup->accept();
  progress = nullptr;
  stage = nullptr;
  cancel = nullptr;
  working = false;
  canCancel = false;
  updateTray();
  refreshViews();
  if (quitting)
    return;
  auto entries = obj["entries"].toArray();
  auto title = val(obj, "title", "Installation results");
  auto d = dialog(title, 495);
  d->setProperty("suggestedHeight", entries.size() > 1 ? 500 : 335);
  auto l = column(d, 16, 14);
  l->addWidget(label(title, "brand"));
  auto body = detailsArea(l, "Results");
  if (entries.isEmpty())
    body->addWidget(label(
        val(obj, "error", "Review expired. Please try again."), "bad", true));
  for (auto v : entries) {
    auto e = v.toObject();
    auto app = val(e, "app"), outcome = val(e, "outcome");
    auto info = card(body);
    auto row = line(nullptr, 0, 7);
    row->addWidget(art(app.toLower(), 26));
    row->addWidget(appHeading(app));
    row->addWidget(label(
        outcome, outcome == "Failed"                              ? "bad"
                 : outcome == "Cancelled" || outcome == "Skipped" ? "warning"
                                                                  : "good"));
    row->addStretch();
    if (!val(e, "observed").isEmpty()) {
      for (auto item : state.value("rows").toArray()) {
        auto r = item.toObject();
        if (val(r, "app") == app && val(r, "location") == val(e, "instance") &&
            r["canLaunch"].toBool()) {
          const bool show = r["show"].toBool();
          QString verb = show ? "Show" : "Launch";
          row->addWidget(button(
              verb, show ? "show" : "play", "", verb + " " + app,
              [this, d, r, show] {
                d->accept();
                send({{"cmd", "launch"}, {"id", val(r, "id")}, {"show", show}});
              }));
          break;
        }
      }
    }
    info->addLayout(row);
    field(info, "Location", val(e, "instance"));
    field(info, "Target", val(e, "target"));
    field(info, "Detected", val(e, "observed"));
    info->addWidget(label(val(e, "integrity"), "strong", true));
    info->addWidget(selectable(val(e, "message"), "meta"));
    if (outcome == "Uninstalled")
      info->addWidget(button("Backups", "folder", "quiet", "Uninstall backups",
                             [this, d] {
                               d->accept();
                               command("backups");
                             }),
                      0, Qt::AlignLeft);
    if (!val(obj, "migrated").isEmpty())
      for (auto item : state.value("rows").toArray()) {
        auto source = item.toObject();
        if (val(source, "id") == val(obj, "migrated"))
          info->addWidget(button("Previous installation…", "folder", "quiet",
                                 "Previous installation options",
                                 [this, d, source] {
                                   d->accept();
                                   installationOptions(source);
                                 }),
                          0, Qt::AlignLeft);
      }
  }
  auto actions = line(nullptr, 0, 8);
  actions->addWidget(
      button("History", "history", "quiet", "View history", [this, d] {
        d->accept();
        navigate("History");
      }));
  actions->addStretch();
  actions->addWidget(
      button("Done", "", "primary", "Done", [d] { d->accept(); }));
  l->addLayout(actions);
  present(d);
}
