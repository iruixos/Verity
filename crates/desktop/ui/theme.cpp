#include "shell.h"
#include <QDateTime>
#include <QFile>
#include <QFontInfo>
#include <QKeyEvent>
#include <QListView>
#include <QPainter>
#include <QRegularExpression>
#include <QScreen>
#include <QScrollBar>
#include <QStyle>
#include <QStyleHints>
#include <QStyledItemDelegate>
#include <QSvgRenderer>
#include <QTextEdit>
#include <QWheelEvent>

namespace ui {
static bool darkMode = true;
static const Colors graphite = {
    "#101014", "#19191e", "#1e1e24", "#27272e", "#35353e", "#f5f5f5", "#aaaab6",
    "#ff927b", "#69daa4", "#f6c877", "#ff848d", "#34232e", "#ff963f"};
static const Colors paper = {
    "#f6f6f8", "#ffffff", "#f8f8fa", "#ececf1", "#dbdbe3", "#22222b", "#5e5e6d",
    "#a52c60", "#136e45", "#825308", "#b52439", "#f9e9ef", "#aa265c"};
// iruixos Spectrum uses the indigo surfaces from Theme Control and the
// selection/link pairs from the five IruixosSpectrum*.colors schemes.
// Keep the existing amber warning distinct from the cyan keyboard focus.
static const Colors spectrum = {
    "#0c0e1a", "#10111d", "#1a1c30", "#292c49", "#353954", "#f9f6fa", "#aeb4cf",
    "#d5b0ed", "#94dbac", "#f6c877", "#ff898d", "#292344", "#8cdcff"};
const QList<Accent> &spectrumAccents() {
  static const QList<Accent> accents{{"Blue", "#1c9ad7", "#7ec5e8"},
                                     {"Purple", "#b674df", "#d5b0ed"},
                                     {"Pink", "#fa419f", "#fc93c8"},
                                     {"Coral", "#ff6479", "#ffa7b3"},
                                     {"Tangerine", "#ff853e", "#ffb991"}};
  return accents;
}
static const Accent *selected = nullptr;
static Colors current = graphite;
const Colors &colors() { return current; }
bool isDark() { return darkMode; }
bool isSpectrum() { return selected != nullptr; }
QString selectionColor() { return selected ? selected->swatch : "#ae255d"; }
QString managerInk() { return isSpectrum() ? "#10111d" : "#21131f"; }
struct CardColors {
  QString silverWash, silverLine, orangeWash, orangeLine, greenWash, greenLine,
      label, orange;
};
static const CardColors &cardColors() {
  static const CardColors graphiteCards = {"#393b45", "#474953", "#482d20",
                                           "#63412b", "#173d31", "#2a5445",
                                           "#d9d9e0", "#ffac65"};
  static const CardColors paperCards = {"#dee1e9", "#caced8", "#ffe1c7",
                                        "#ebc3a0", "#d6f3e3", "#a9dac1",
                                        "#464652", "#9b410b"};
  static const CardColors spectrumCards = {"#373e56", "#515b79", "#452d36",
                                           "#704347", "#183d3e", "#2a5659",
                                           "#cdd3f1", "#ffb991"};
  return isSpectrum() ? spectrumCards : isDark() ? graphiteCards : paperCards;
}
QString updateOrange() { return cardColors().orange; }
qreal textScale() {
  static const qreal factor =
      qBound(1., QFontInfo(QApplication::font()).pixelSize() / 14., 1.55);
  return factor;
}
int zoom = 100;
int px(int logical) { return qRound(logical * zoom / 100.); }

// Qt and the compositor already handle device scaling. Apply the user's
// additional zoom only to this window, including its menus and focus rings.
void styleWindow(QWidget *window) {
  QString scaled;
  // A dialog opened from a magnified panel still uses manager zoom.
  // Override the parent's stylesheet even when the manager is at 100%.
  if (zoom == 100 && window->parentWidget() &&
      !window->parentWidget()->styleSheet().isEmpty())
    scaled = qApp->styleSheet();
  if (zoom != 100) {
    const QString base = qApp->styleSheet();
    static const QRegularExpression pixels(R"((\d+)px)");
    auto matches = pixels.globalMatch(base);
    qsizetype from = 0;
    while (matches.hasNext()) {
      const auto match = matches.next();
      scaled += base.mid(from, match.capturedStart() - from);
      scaled += QString::number(px(match.captured(1).toInt())) + "px";
      from = match.capturedEnd();
    }
    scaled += base.mid(from);
  }
  if (window->styleSheet() != scaled)
    window->setStyleSheet(scaled);
}
void appearance(bool dark, const QString &spectrumAccent) {
  const Accent *next = nullptr;
  if (!spectrumAccent.isEmpty()) {
    for (const auto &accent : spectrumAccents())
      if (accent.name == spectrumAccent)
        next = &accent;
  }
  if (darkMode == dark && selected == next && !qApp->styleSheet().isEmpty())
    return;
  darkMode = dark;
  selected = next;
  current = selected ? spectrum : dark ? graphite : paper;
  if (selected)
    current.accent = selected->link;
  const auto &c = colors();
  const auto &cards = cardColors();
  QPalette p = qApp->palette();
  p.setColor(QPalette::Window, c.surface);
  p.setColor(QPalette::WindowText, c.text);
  p.setColor(QPalette::Base, c.panel);
  p.setColor(QPalette::AlternateBase, c.raised);
  p.setColor(QPalette::Text, c.text);
  p.setColor(QPalette::Button, c.raised);
  p.setColor(QPalette::ButtonText, c.text);
  p.setColor(QPalette::Highlight, QColor(selectionColor()));
  p.setColor(QPalette::HighlightedText,
             selected ? QColor("#0a0b16") : Qt::white);
  p.setColor(QPalette::Link, c.accent);
  p.setColor(QPalette::ToolTipBase, c.raised);
  p.setColor(QPalette::ToolTipText, c.text);
  p.setColor(QPalette::Disabled, QPalette::Text, c.secondary);
  p.setColor(QPalette::Disabled, QPalette::ButtonText, c.secondary);
  qApp->setPalette(p);
  QString sheet = R"CSS(
QWidget { color: @text; font-size: 13px; }
QWidget#window, QDialog, QWidget#body { background: @surface; }
QWidget#compact { background: @surface; border: 1px solid @line; border-radius: 14px; }
QWidget#side { background: @canvas; border-right: 1px solid @line; }
QWidget#footer { background: @canvas; border-top: 1px solid @line; border-bottom-left-radius: 13px; border-bottom-right-radius: 13px; }
QWidget#stat, QWidget#card { background: @panel; border: 1px solid @line; border-radius: 10px; }
QWidget#stat[tone="large"] { background: qlineargradient(x1:0,y1:0,x2:1,y2:1,stop:0 @silverWash,stop:1 @panel); border-color:@silverLine; }
QWidget#stat[tone="v"] { background: qlineargradient(x1:0,y1:0,x2:1,y2:1,stop:0 @orangeWash,stop:1 @panel); border-color:@orangeLine; }
QWidget#stat[tone="positive"] { background: qlineargradient(x1:0,y1:0,x2:1,y2:1,stop:0 @greenWash,stop:1 @panel); border-color:@greenLine; }
QWidget#stat QLabel#small, QWidget#stat QLabel#meta { color: @statText; }
QWidget#summary { background: qlineargradient(x1:0,y1:0,x2:1,y2:1,stop:0 @tint,stop:0.85 @panel); border: 1px solid @line; border-radius: 10px; }
QWidget#notice { background: @tint; border: 1px solid @line; border-radius: 8px; }
QWidget#divider { background: @line; max-height: 1px; min-height: 1px; }
QLabel { background: transparent; border: none; }
QLabel#title { font-size: 21px; font-weight: 680; }
QLabel#brand { font-size: 19px; font-weight: 680; }
QLabel#subtitle { font-size: 15px; font-weight: 650; }
QLabel#h { font-size: 13px; font-weight: 650; }
QLabel#small { color: @secondary; font-size: 11px; }
QLabel#meta { color: @secondary; font-size: 12px; }
QLabel#strong, QTextEdit#strong { font-weight: 620; font-size: 12px; }
QTextEdit[pathText="true"] { background: transparent; border: 1px solid transparent; padding: 0; }
QTextEdit[pathText="true"]:focus { border-color: @highlight; }
QTextEdit#meta { color: @secondary; font-size: 12px; }
QTextEdit#small { color: @secondary; font-size: 11px; }
QLabel#version, QLabel#versionOffer { font-weight: 600; font-size: 13px; }
QLabel#versionOffer { color: @accent; }
QLabel#large { font-size: 22px; font-weight: 660; }
QLabel#v { font-size: 22px; font-weight: 670; color: @orange; }
QLabel#positive { font-size: 22px; font-weight: 670; color: @good; }
QLabel#good { font-size: 12px; font-weight: 600; color: @good; }
QLabel#warning { font-size: 12px; font-weight: 600; color: @warn; }
QLabel#bad { font-size: 12px; font-weight: 600; color: @danger; }
QLabel#accent { font-size: 12px; font-weight: 600; color: @accent; }
QLabel#badge { background: @tint; color: @accent; border-radius: 8px; padding: 1px 5px; font-weight: 650; font-size: 11px; }
QLabel#brandLarge { font-size: 26px; font-weight: 660; }
QPushButton, QComboBox, QLineEdit { background: @raised; padding: 6px 10px; border-radius: 7px; border: 1px solid @line; font-size: 12px; min-height: 18px; color: @text; }
QPushButton { font-weight: 590; }
QPushButton#primary { background: qlineargradient(x1:0,y1:0,x2:1,y2:0.8,stop:0 #aa2267,stop:1 #ac4028); color: white; border: 1px solid #bd475e; }
QPushButton#primary:hover { background: qlineargradient(x1:0,y1:0,x2:1,y2:0.8,stop:0 #be2373,stop:1 #b44529); }
QPushButton#primary:disabled, QPushButton#warning:disabled, QPushButton:disabled { color: @secondary; background: @panel; border-color: @line; }
QPushButton#icon, QPushButton#quiet, QPushButton#name, QPushButton#nav, QPushButton#filter { background: transparent; color: @secondary; border: 1px solid transparent; }
QPushButton#nav, QPushButton#selected { font-size: 13px; font-weight: 530; border: 2px solid transparent; padding: 8px 9px; text-align:left; }
QPushButton#selected { background: @raised; border-left: 2px solid #ef2996; color: @text; }
QPushButton#icon { padding: 2px; }
QPushButton#name { border: 2px solid transparent; min-height: 16px; padding: 0; color: @text; font-weight: 660; font-size: 13px; text-align:left; }
QPushButton#quiet { padding: 4px; }
QPushButton#section { background:transparent; font-size:11px; font-weight:500; color:@secondary; border:2px solid transparent; padding:5px 4px 5px 10px; text-align:left; }
QPushButton#section:hover { color:@text; background:@raised; }
QPushButton#section:checked { color:@text; background:@tint; }
QPushButton#section:focus { border:2px solid @highlight; padding:5px 4px 5px 10px; }
QPushButton#filter, QPushButton#active { font-size: 11px; padding: 3px 8px; }
QPushButton#active { background:@raised; color:@text; border-color:@raised; }
QPushButton#manager { background: qlineargradient(x1:0,y1:0,x2:1,y2:0.3,stop:0 #ff4baa,stop:0.52 #ff706e,stop:1 #ff9c43); color:@managerInk; border:2px solid transparent; padding: 7px 34px 7px 10px; font-weight:660; text-align:left; }
QPushButton#manager:hover { background: qlineargradient(x1:0,y1:0,x2:1,y2:0.3,stop:0 #ff65b9,stop:0.52 #ff857d,stop:1 #ffb05e); }
QPushButton#manager:pressed { background: qlineargradient(x1:0,y1:0,x2:1,y2:0.3,stop:0 #f63c9e,stop:1 #fa8938); color:@managerInk; }
QPushButton#warning { color:@danger; }
QPushButton#failure { background:@tint; color:@warn; }
QPushButton#failure:hover { border-color:@warn; }
QPushButton#failure:focus { border:2px solid @highlight; }
QPushButton:hover, QComboBox:hover { border-color: @secondary; }
QPushButton#icon:hover, QPushButton#quiet:hover, QPushButton#nav:hover, QPushButton#filter:hover { background: @raised; color:@text; }
QPushButton#name:hover { color: @accent; }
QPushButton:pressed, QPushButton#primary:pressed { background: @tint; color:@text; }
QPushButton:focus, QPushButton#primary:focus, QPushButton#icon:focus, QPushButton#nav:focus,
QPushButton#selected:focus, QPushButton#name:focus, QPushButton#quiet:focus, QPushButton#filter:focus, QPushButton#active:focus,
QComboBox:focus,QCheckBox:focus,QLineEdit:focus,QPlainTextEdit:focus,QScrollArea:focus { border: 2px solid @highlight; }
QCheckBox { border: 2px solid transparent; border-radius: 4px; spacing: 6px; }
QCheckBox::indicator { width: 16px; height: 16px; border: 1px solid @secondary; border-radius: 4px; background: @surface; }
QCheckBox::indicator:hover { border-color: @highlight; }
QCheckBox::indicator:checked { background: #ae255d; border-color: @accent; image: url(:/check.svg); }
QComboBox { padding-right: 26px; combobox-popup: 0; }
QComboBox::drop-down { subcontrol-origin: padding; subcontrol-position: center right; width: 23px; border: none; }
QComboBox::down-arrow { image: url(:/down.svg); height: 12px; width: 12px; }
QPushButton:focus, QComboBox:focus { padding: 5px 9px; }
QComboBox:focus { padding-right: 25px; }
QPushButton#icon:focus { padding: 1px; }
QPushButton#edition { background:@panel; border:2px solid @line; border-radius:10px; padding:0; }
QPushButton#edition:hover { background:@raised; border-color:@accent; }
QPushButton#edition:pressed { background:@tint; }
QPushButton#edition:focus { padding:0; border-color:@highlight; }
QPushButton#disclosure { background:transparent; border:2px solid transparent; border-radius:8px; padding:0; }
QPushButton#disclosure:hover { background:@raised; }
QPushButton#disclosure:pressed { background:@tint; }
QPushButton#disclosure:focus { padding:0; border-color:@highlight; }
QPushButton#filter:focus, QPushButton#active:focus { padding: 2px 7px; }
QPushButton#quiet:focus { padding: 3px; }
QPushButton#manager:focus { padding: 7px 34px 7px 10px; border: 2px solid @text; }
QPushButton#nav[compactNav="true"], QPushButton#selected[compactNav="true"] { text-align: center; padding: 8px 0; }
QComboBox QAbstractItemView { background: @raised; color:@text; selection-background-color:#a5235e; selection-color:white; }
QScrollArea { border: none; background: transparent; }
QScrollArea > QWidget > QWidget { background: transparent; }
QScrollBar:vertical { background: transparent; margin: 0; width: 12px; }
QScrollBar::handle:vertical { margin-left: 5px; background:@secondary; border-radius:3px; min-height:22px; }
QScrollBar::handle:vertical:hover { background:@accent; }
QScrollBar::add-line:vertical,QScrollBar::sub-line:vertical { height:0; }
QScrollBar::add-page:vertical,QScrollBar::sub-page:vertical { background:transparent; }
QLabel#panelHint { background: @raised; color: @text; font-size: 12px; padding: 5px 8px; border: 1px solid @secondary; border-radius: 7px; }
/* The XEmbed balloon draws a pale background even with a dark palette. */
QBalloonTip QLabel { color: #10111d; }
QToolTip { background: @raised; color:@text; padding: 5px; border:1px solid @line; }
QMenu { background:@surface; color:@text; padding:5px; border:1px solid @line; border-radius:8px; }
QMenu::item { padding:6px 20px; border-radius:4px; }
QMenu::item:selected { background:@raised; }
QMenu::item:disabled {color:@secondary;}
QPlainTextEdit:focus { padding: 5px; }
QPlainTextEdit { background:@panel; color:@text; padding:6px; border:1px solid @line; border-radius:8px; font-size:12px; }
QProgressBar { background:@line; border:0; border-radius:4px; min-height:8px; max-height:8px; }
QProgressBar::chunk { border-radius:4px; background:qlineargradient(x1:0,y1:0,x2:1,y2:0,stop:0 @progressStart,stop:1 @progressEnd); }
)CSS";
  if (selected) {
    // Use the artwork ramp only for the fine rule. The brighter action
    // gradient matches Theme Control and keeps dark text legible throughout.
    sheet += R"CSS(
QWidget#spectrumRule { min-height:2px; max-height:2px; border-radius:1px; background:qlineargradient(x1:0,y1:0,x2:1,y2:0,stop:0 #f15c22,stop:0.387527 #ea0d8c,stop:0.688354 #812a8f,stop:1 #1c9ad7); }
QPushButton#selected { border-left-color:@selection; }
QPushButton#active, QPushButton#section:checked { background:@tint; color:@accent; }
QPushButton#active { border-color:@selection; }
QPushButton#manager, QPushButton#primary:enabled { background:qlineargradient(x1:0,y1:0,x2:1,y2:0,stop:0 #ed8ed8,stop:0.5 #b994ff,stop:1 #55cafa); color:@managerInk; border-color:transparent; }
QPushButton#manager:hover, QPushButton#primary:enabled:hover { background:qlineargradient(x1:0,y1:0,x2:1,y2:0,stop:0 #fcabea,stop:0.5 #d5b0ed,stop:1 #a9dcff); }
QPushButton#manager:pressed, QPushButton#primary:enabled:pressed { background:@selection; color:@managerInk; }
QPushButton#manager:focus, QPushButton#primary:enabled:focus, QPushButton#active:focus { border:2px solid @highlight; }
QComboBox QAbstractItemView { selection-background-color:@selection; selection-color:#0a0b16; }
QCheckBox::indicator:checked { background:#4f3471; border-color:@accent; }
QProgressBar::chunk { background:qlineargradient(x1:0,y1:0,x2:1,y2:0,stop:0 #ed8ed8,stop:0.5 #b994ff,stop:1 #55cafa); }
)CSS";
    sheet.replace("@selection", selected->swatch);
  }
  sheet.replace("@canvas", c.canvas)
      .replace("@surface", c.surface)
      .replace("@raised", c.raised)
      .replace("@panel", c.panel)
      .replace("@line", c.line)
      .replace("@secondary", c.secondary)
      .replace("@text", c.text)
      .replace("@accent", c.accent)
      .replace("@good", c.good)
      .replace("@danger", c.danger)
      .replace("@warn", c.warn)
      .replace("@tint", c.tint)
      .replace("@managerInk", managerInk())
      .replace("@silverWash", cards.silverWash)
      .replace("@silverLine", cards.silverLine)
      .replace("@orangeWash", cards.orangeWash)
      .replace("@orangeLine", cards.orangeLine)
      .replace("@greenWash", cards.greenWash)
      .replace("@greenLine", cards.greenLine)
      .replace("@statText", cards.label)
      .replace("@orange", cards.orange)
      .replace("@progressStart", dark ? "#fa319f" : "#a5235e")
      .replace("@progressEnd", dark ? "#ff963f" : "#ae431b")
      .replace("@highlight", c.highlight);
  const auto sizeFactor = textScale();
  if (sizeFactor > 1.01) {
    for (int n = 28; n >= 11; n--)
      sheet.replace(QString("font-size: %1px").arg(n),
                    QString("font-size: %1px").arg(qRound(n * sizeFactor)));
  }
  qApp->setStyleSheet(sheet);
}
namespace {
// Fusion's menu-style combo on Qt 6.4 can allocate space for fewer items
// than it paints, even for a two-entry list. Use a normal item view with
// one measured height per row. Keep keyboard navigation and accessibility.
class OptionDelegate final : public QStyledItemDelegate {
public:
  using QStyledItemDelegate::QStyledItemDelegate;
  QSize sizeHint(const QStyleOptionViewItem &option,
                 const QModelIndex &index) const override {
    auto size = QStyledItemDelegate::sizeHint(option, index);
    size.rheight() += qMax(6, option.fontMetrics.height() / 2);
    size.rwidth() += 12;
    return size;
  }
};
class Choice final : public QComboBox {
public:
  explicit Choice(QWidget *parent) : QComboBox(parent) {
    auto list = new QListView;
    list->setUniformItemSizes(true);
    list->setFrameShape(QFrame::NoFrame);
    list->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    setView(list);
    setItemDelegate(new OptionDelegate(this));
  }
  void showPopup() override {
    if (!count())
      return;
    auto list = view();
    list->ensurePolished();
    const int item = qMax(1, list->sizeHintForRow(0));
    const auto room = screen()->availableGeometry().size();
    // A historical release catalogue can be longer than the display.
    const int rows = qBound(1, (room.height() - 24) / item, count());
    setMaxVisibleItems(rows);
    list->setMinimumHeight(rows * item);
    list->setMinimumWidth(qMin(
        room.width() - 12, qMax(width() - 2, list->sizeHintForColumn(0) + 12)));
    list->setVerticalScrollBarPolicy(rows == count() ? Qt::ScrollBarAlwaysOff
                                                     : Qt::ScrollBarAsNeeded);
    QComboBox::showPopup();
  }
};
} // namespace
QComboBox *choice(QWidget *parent) { return new Choice(parent); }

QWidget *frame(const QString &role) {
  auto w = new QWidget;
  w->setObjectName(role);
  if (!role.isEmpty())
    w->setAttribute(Qt::WA_StyledBackground);
  return w;
}
QVBoxLayout *column(QWidget *w, int margin, int gap) {
  auto l = new QVBoxLayout(w);
  margin = px(margin);
  l->setContentsMargins(margin, margin, margin, margin);
  l->setSpacing(px(gap));
  return l;
}
QHBoxLayout *line(QWidget *w, int margin, int gap) {
  auto l = new QHBoxLayout(w);
  margin = px(margin);
  l->setContentsMargins(margin, margin, margin, margin);
  l->setSpacing(px(gap));
  return l;
}
QScrollArea *scroll(QWidget *w) {
  auto v = new QScrollArea;
  v->setWidgetResizable(true);
  v->setFrameShape(QFrame::NoFrame);
  v->setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
  v->setWidget(w);
  v->setFocusPolicy(Qt::NoFocus);
  v->setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Expanding);
  return v;
}
// Measure the layout at the width it will have *without* a scrollbar.
// sizeHint alone assumes an arbitrary line length for wrapped labels.
void fitContents(QWidget *window, int maxHeight, Fit mode) {
  window->ensurePolished();
  if (window->layout())
    window->layout()->activate();
  QScrollArea *scroll = nullptr;
  for (auto view : window->findChildren<QScrollArea *>())
    if (view->window() == window && view->isVisibleTo(window)) {
      scroll = view;
      break;
    }
  if (!scroll || !scroll->widget() || !scroll->widget()->layout())
    return;
  auto content = scroll->widget();
  auto layout = content->layout();
  content->ensurePolished();
  layout->activate();
  const auto viewport = scroll->maximumViewportSize();
  if (viewport.isEmpty())
    return;
  int desired = layout->hasHeightForWidth()
                    ? layout->totalHeightForWidth(viewport.width())
                    : layout->totalSizeHint().height();
  desired = qMax(desired, content->minimumSizeHint().height());
  const int chrome = window->height() - viewport.height();
  const int height = qMin(maxHeight, chrome + desired + px(3));
  if (mode == Fit::Panel)
    window->setFixedHeight(qMin(maxHeight, qMax(chrome + px(48), height)));
  else if (mode == Fit::Dialog || height > window->height())
    window->resize(window->width(), height);
}

// Some window managers restore a single saved rectangle to every window
// with the same desktop ID, sometimes retrying a second after mapping.
// Advertise the measured opening size through the normal window hints
// during that period. Leave the position to the compositor and return
// normal manual resizing afterwards. No global rules or polling.
void openingSize(QWidget *window, const QSize &minimum) {
  auto timer =
      window->findChild<QTimer *>("openingSize", Qt::FindDirectChildrenOnly);
  if (!timer) {
    timer = new QTimer(window);
    timer->setObjectName("openingSize");
    timer->setSingleShot(true);
    QObject::connect(timer, &QTimer::timeout, window, [window, timer] {
      window->setMinimumSize(timer->property("minimum").toSize());
      if (qobject_cast<QDialog *>(window))
        window->setMaximumSize(QWIDGETSIZE_MAX, QWIDGETSIZE_MAX);
    });
  }
  timer->setProperty("minimum", minimum);
  window->setMinimumSize(window->size());
  if (qobject_cast<QDialog *>(window))
    window->setMaximumSize(window->size());
  timer->start(1400);
}

QLabel *label(const QString &text, const QString &role, bool wrap) {
  auto l = new QLabel;
  l->setObjectName(role);
  l->setTextFormat(Qt::PlainText);
  l->setWordWrap(wrap);
  l->setText(text);
  l->setMinimumWidth(0);
  if (wrap)
    l->setSizePolicy(QSizePolicy::Ignored, QSizePolicy::Preferred);
  return l;
}
// QLabel cannot split a long, unbroken checksum inside a file path. A
// read-only plain-text document wraps at grapheme boundaries and preserves
// the exact value for selection, accessibility, and copying.
class PathText final : public QTextEdit {
public:
  PathText(const QString &text, const QString &role) {
    setObjectName(role);
    setProperty("pathText", true);
    setReadOnly(true);
    setAcceptRichText(false);
    setFrameStyle(QFrame::NoFrame);
    setVerticalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    setHorizontalScrollBarPolicy(Qt::ScrollBarAlwaysOff);
    setTabChangesFocus(true);
    setWordWrapMode(QTextOption::WrapAtWordBoundaryOrAnywhere);
    document()->setDocumentMargin(0);
    setPlainText(text);
    QSizePolicy policy(QSizePolicy::Ignored, QSizePolicy::Preferred);
    policy.setHeightForWidth(true);
    setSizePolicy(policy);
  }
  QSize minimumSizeHint() const override {
    return {0, fontMetrics().height() + 2};
  }
  QSize sizeHint() const override { return minimumSizeHint(); }
  int heightForWidth(int width) const override {
    QTextDocument layout;
    layout.setDefaultFont(font());
    layout.setDefaultTextOption(document()->defaultTextOption());
    layout.setDocumentMargin(0);
    layout.setPlainText(toPlainText());
    layout.setTextWidth(qMax(1, width - 4));
    return qCeil(layout.size().height()) + 4;
  }
  void wheelEvent(QWheelEvent *e) override { e->ignore(); }
};

QWidget *selectable(const QString &text, const QString &role) {
  static const QRegularExpression longPart("[^\\s/]{24,}");
  if (text.contains(longPart))
    return new PathText(text, role);
  auto value = label(text, role, true);
  value->setTextInteractionFlags(Qt::TextSelectableByMouse |
                                 Qt::TextSelectableByKeyboard);
  return value;
}
QLabel *appHeading(const QString &name, const QString &role) {
  auto app = label(name, role);
  app->ensurePolished();
  app->setMinimumWidth(
      px(app->fontMetrics().horizontalAdvance("LinkWatch") + 2));
  return app;
}
static QString markPath() {
  return isSpectrum() ? QStringLiteral(":/verity-mark-spectrum.svg")
                      : QStringLiteral(":/verity-mark.svg");
}
QLabel *art(const QString &name, int size) {
  auto l = label("");
  size = px(size);
  l->setFixedSize(size, size);
  const auto path =
      name == "verity" ? markPath() : ":/" + name + ".svg";
  l->setPixmap(QIcon(path).pixmap(QSize(size, size), qApp->devicePixelRatio()));
  l->setAlignment(Qt::AlignCenter);
  return l;
}
QIcon glyph(const QString &name, const QString &color) {
  if (name.isEmpty())
    return {};
  QFile f(":/" + name + ".svg");
  if (!f.open(QIODevice::ReadOnly))
    return {};
  QByteArray svg = f.readAll()
                       .replace("#ffffff", color.toLatin1())
                       .replace("#858590", color.toLatin1());
  QSvgRenderer renderer(svg);
  QPixmap p(64, 64);
  p.fill(Qt::transparent);
  QPainter painter(&p);
  renderer.render(&painter);
  painter.end();
  return QIcon(p);
}
QIcon trayIcon(Badge badge) {
  if (badge == Badge::Normal)
    return QIcon(markPath());
  // Composite the badge into the regular pixmap too, for hosts without
  // SNI overlays. Use shapes that remain recognisable on a 16 px panel.
  QSvgRenderer logo(markPath());
  QIcon result;
  const QColor ink("#19151c");
  for (int size : {16, 22, 24, 32, 48, 64, 128}) {
    QPixmap canvas(size, size);
    canvas.fill(Qt::transparent);
    QPainter p(&canvas);
    p.setRenderHint(QPainter::Antialiasing);
    p.setWindow(0, 0, 100, 100);
    logo.render(&p, QRectF(-9, -6, 92, 92));
    p.setPen(QPen(ink, 4, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
    if (badge == Badge::Attention) {
      p.setBrush(QColor("#ffda49"));
      p.drawPolygon(QPolygonF{{68, 36}, {98, 92}, {38, 92}});
      p.setPen(QPen(ink, 7, Qt::SolidLine, Qt::RoundCap));
      p.drawLine(68, 56, 68, 69);
      p.drawPoint(68, 81);
    } else {
      p.setBrush(QColor("#ff9251"));
      p.drawEllipse(QPointF(71, 69), 27, 27);
      p.setPen(QPen(ink, 7, Qt::SolidLine, Qt::RoundCap, Qt::RoundJoin));
      p.drawLine(71, 56, 71, 82);
      p.drawPolyline(QPolygonF{{58, 69}, {71, 56}, {84, 69}});
    }
    p.end();
    result.addPixmap(canvas);
  }
  return result;
}
QLabel *symbol(const QString &name, int size, const QString &color) {
  auto l = label("");
  size = px(size);
  l->setFixedSize(size, size);
  l->setPixmap(
      glyph(name, color).pixmap(QSize(size, size), qApp->devicePixelRatio()));
  return l;
}
LayoutButton::LayoutButton() {
  setCursor(Qt::PointingHandCursor);
  setAutoDefault(false);
  setFocusPolicy(Qt::StrongFocus);
  setSizePolicy(QSizePolicy::Expanding, QSizePolicy::Preferred);
}
void LayoutButton::keyPressEvent(QKeyEvent *event) {
  if (event->key() == Qt::Key_Return || event->key() == Qt::Key_Enter) {
    if (!event->isAutoRepeat())
      click();
    event->accept();
    return;
  }
  QPushButton::keyPressEvent(event);
}
QPushButton *button(const QString &text, const QString &icon,
                    const QString &style, const QString &desc,
                    const Callback &clicked) {
  auto b = new QPushButton(text);
  b->setObjectName(style);
  b->setAccessibleName(desc.isEmpty() ? text : desc);
  b->setCursor(Qt::PointingHandCursor);
  stamp(b, b->accessibleName());
  if (!desc.isEmpty() && (text.isEmpty() || text != desc))
    b->setToolTip(desc.toHtmlEscaped());
  b->setAutoDefault(false);
  b->setFocusPolicy(Qt::StrongFocus);
  if (!icon.isEmpty()) {
    auto fg = colors().text;
    if (style == "manager" || (style == "primary" && isSpectrum()))
      fg = managerInk();
    else if (style == "primary")
      fg = "#ffffff";
    else if (style == "icon" || style == "nav" || style == "quiet")
      fg = colors().secondary;
    b->setIcon(glyph(icon, fg));
    int size = px(text.isEmpty() ? 16 : 15);
    b->setIconSize({size, size});
  }
  if (style == "icon")
    b->setFixedSize(px(30), px(30));
  QObject::connect(b, &QPushButton::clicked, b, clicked);
  return b;
}
void replace(QWidget *container, QWidget *child) {
  auto l = container->layout();
  if (auto item = l->takeAt(0)) {
    item->widget()->hide();
    // Deferred deletion must not leave a stale scroll area discoverable
    // during a synchronous resize or a second refresh.
    item->widget()->setParent(nullptr);
    item->widget()->deleteLater();
    delete item;
  }
  l->addWidget(child);
  if (container->isVisible())
    child->show();
}
void stamp(QWidget *w, const QString &role) { w->setProperty("key", role); }
QString localTimestamp(qint64 t, const QString &format) {
  if (t <= 0)
    return "Never";
  const auto local = QDateTime::fromSecsSinceEpoch(t).toLocalTime();
  const QLocale locale;
  if (format != "12-hour" && format != "24-hour")
    return locale.toString(local, QLocale::ShortFormat);
  // Preserve the user's date order, local time zone and language.
  return locale.toString(local.date(), QLocale::ShortFormat) + " " +
         locale.toString(local.time(),
                         format == "12-hour" ? "h:mm AP" : "HH:mm");
}
QString bytes(qint64 count) {
  return QString::number(double(count) / 1048576., 'f', 1) + " MiB";
}
QString val(const QJsonObject &o, const QString &k, const QString &otherwise) {
  QString value = o.value(k).toString();
  return value.isEmpty() ? otherwise : value;
}
} // namespace ui
