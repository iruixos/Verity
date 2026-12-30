// Adapted from iruixos DiskLens, Vocum and LinkWatch. Copyright 2026 iruixos.
// MIT, see LICENSE.
#pragma once

#include <QAbstractButton>
#include <QVariantAnimation>

namespace ui {

bool allowsMotion(const QWidget &widget);

class BrandCredit : public QAbstractButton {
public:
  explicit BrandCredit(QWidget *parent = nullptr);
  void setReducedMotion(bool value);
  bool reducedMotion() const { return reducedMotion_; }
  QSize sizeHint() const override;

protected:
  bool event(QEvent *event) override;
  void paintEvent(QPaintEvent *event) override;
  void keyPressEvent(QKeyEvent *event) override;

private:
  void animateLid();

  const int cubeSize, margin, gap;
  QVariantAnimation lid_, inside_;
  bool hovered_ = false, reducedMotion_ = false;
};

} // namespace ui
