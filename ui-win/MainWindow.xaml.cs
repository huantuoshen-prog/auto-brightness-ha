using System.Net.Http;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using System.Windows.Threading;
using Wpf.Ui;
using Wpf.Ui.Appearance;
using Wpf.Ui.Controls;

namespace AutoBrightnessUI;

public partial class MainWindow : FluentWindow
{
    private readonly string _baseUrl;
    private readonly HttpClient _http = new() { Timeout = TimeSpan.FromSeconds(8) };
    private readonly DispatcherTimer _timer;
    private readonly SnackbarService _snackbar = new();
    private JsonObject? _currentConfig;
    private List<(double Lux, double Brightness)> _curvePoints = [];
    private double? _liveLux;
    private int? _liveScreen;
    private bool _formInitialized;
    private bool _updatingUi;
    private bool _draggingSlider;
    private int _currentPage;
    private int _draggingPointIndex = -1;
    private int _hoveredPointIndex = -1;
    private DateTime _curveHoldUntilUtc = DateTime.MinValue;
    private double _dragMaxLog = Math.Log(1001);
    private const double CurvePadL = 48, CurvePadR = 24, CurvePadT = 18, CurvePadB = 28;

    public MainWindow(int port)
    {
        InitializeComponent();
        SystemThemeWatcher.Watch(this, WindowBackdropType.None, true);
        _snackbar.SetSnackbarPresenter(SnackbarPresenter);

        _baseUrl = $"http://127.0.0.1:{port}";
        _timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(2200) };
        _timer.Tick += async (_, _) => await RefreshStatusAsync();
    }

    private async void Window_Loaded(object sender, RoutedEventArgs e)
    {
        if (PresentationSource.FromVisual(this) is System.Windows.Interop.HwndSource src && src.CompositionTarget != null)
        {
            var bg = (Background as SolidColorBrush)?.Color ?? Color.FromRgb(0x20, 0x20, 0x20);
            src.CompositionTarget.BackgroundColor = Color.FromRgb(bg.R, bg.G, bg.B);
        }
        await RefreshStatusAsync();
        _timer.Start();
    }

    private void SwitchPage(int idx)
    {
        if (idx == _currentPage) return;
        _currentPage = idx;

        UIElement[] pages = [Page0, Page1, Page2, Page3];
        Wpf.Ui.Controls.Button[] navs = [NavOverview, NavRules, NavHa, NavLogs];
        UIElement[] inds = [Ind0, Ind1, Ind2, Ind3];
        for (int i = 0; i < pages.Length; i++)
        {
            pages[i].Visibility = i == idx ? Visibility.Visible : Visibility.Collapsed;
            navs[i].Appearance = i == idx ? ControlAppearance.Secondary : ControlAppearance.Transparent;
            inds[i].Visibility = i == idx ? Visibility.Visible : Visibility.Collapsed;
        }

        // Authentic WinUI NavigationThemeTransition feel (FillBehavior.Stop prevents holding an offscreen opacity layer)
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        PageHost.BeginAnimation(OpacityProperty, new DoubleAnimation(0.0, 1.0, TimeSpan.FromMilliseconds(180)) { EasingFunction = ease, FillBehavior = FillBehavior.Stop });
        PageSlide.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(14, 0, TimeSpan.FromMilliseconds(220)) { EasingFunction = ease, FillBehavior = FillBehavior.Stop });

        if (idx == 0) DrawCurve();
    }

    private void Nav_Click(object sender, RoutedEventArgs e)
    {
        if (sender is FrameworkElement fe && int.TryParse(fe.Tag?.ToString(), out int idx))
        {
            SwitchPage(idx);
        }
    }

    private void ShowNotice(string title, string message, ControlAppearance appearance = ControlAppearance.Success)
    {
        _snackbar.Show(
            title,
            message,
            appearance,
            new SymbolIcon(appearance == ControlAppearance.Danger ? SymbolRegular.ErrorCircle24 : SymbolRegular.CheckmarkCircle24),
            TimeSpan.FromSeconds(2.6)
        );
    }

    private async Task RefreshStatusAsync()
    {
        try
        {
            var json = await _http.GetStringAsync($"{_baseUrl}/api/status");
            var root = JsonNode.Parse(json)?.AsObject();
            if (root == null) return;

            bool haOk = root["ha_connected"]?.GetValue<bool>() ?? false;
            var disp = root["display"]?.AsObject();
            bool ddcOk = disp?["supported"]?.GetValue<bool>() ?? false;
            string haText = haOk ? "Home Assistant 已连接" : "Home Assistant 未连接";
            string ddcText = ddcOk ? (disp?["name"]?.GetValue<string>() ?? "DDC/CI 就绪") : "未检测到 DDC/CI";
            TxtStatusLine.Text = $"{haText}  ·  {ddcText}";

            _liveLux = root["lux"]?.GetValue<double>();
            _liveScreen = root["screen_brightness"]?.GetValue<int>();

            TxtLux.Text = _liveLux.HasValue ? $"{Math.Round(_liveLux.Value)} lx" : "--";
            TxtScreen.Text = _liveScreen.HasValue ? $"{_liveScreen.Value}%" : "--";

            bool awayDim = root["is_away_dimmed"]?.GetValue<bool>() ?? false;
            bool paused = root["paused_by_manual"]?.GetValue<bool>() ?? false;
            TxtScreenSub.Text = awayDim
                ? "当前处于离座省电模式"
                : paused
                ? "手动优先暂停介入中"
                : "小幅调整自动学进曲线，大幅调整同步带动吸顶灯";

            var lightOn = root["ceiling_on"];
            int lightPct = root["ceiling_pct"]?.GetValue<int>() ?? 0;
            TxtLight.Text = lightOn == null ? "--" : (lightOn.GetValue<bool>() ? $"开 {lightPct}%" : "已关闭");

            var occ = root["occupancy"];
            TxtOcc.Text = occ == null ? "--" : (occ.GetValue<bool>() ? "有人" : "无人");

            if (_liveScreen.HasValue && !_draggingSlider && !SliderManual.IsMouseCaptureWithin)
            {
                _updatingUi = true;
                SliderManual.Value = _liveScreen.Value;
                TxtManualVal.Text = $"{_liveScreen.Value}%";
                _updatingUi = false;
            }

            if (root["config"]?.AsObject() is JsonObject cfg)
            {
                _currentConfig = cfg.DeepClone().AsObject();
                if (_draggingPointIndex < 0 && DateTime.UtcNow >= _curveHoldUntilUtc)
                {
                    _curvePoints.Clear();
                    if (cfg["curve"]?.AsArray() is JsonArray arr)
                    {
                        foreach (var node in arr)
                        {
                            if (node is JsonObject po)
                            {
                                double lx = po["lux"]?.GetValue<double>() ?? 0;
                                double br = po["brightness"]?.GetValue<double>() ?? 50;
                                _curvePoints.Add((lx, br));
                            }
                        }
                    }
                    _curvePoints.Sort((a, b) => a.Lux.CompareTo(b.Lux));
                }

                if (!_formInitialized)
                {
                    _formInitialized = true;
                    _updatingUi = true;
                    SwEnabled.IsChecked = cfg["enabled"]?.GetValue<bool>() ?? true;
                    SwLearning.IsChecked = cfg["learning_enabled"]?.GetValue<bool>() ?? true;
                    SwBidir.IsChecked = cfg["bidirectional_enabled"]?.GetValue<bool>() ?? true;
                    SwAway.IsChecked = cfg["away_dim_enabled"]?.GetValue<bool>() ?? true;

                    int th = cfg["bidirectional_threshold"]?.GetValue<int>() ?? 15;
                    SliderThreshold.Value = th;
                    TxtThresholdVal.Text = $"{th}%";

                    NumAwaySecs.Value = cfg["away_delay_secs"]?.GetValue<int>() ?? 120;
                    NumMinB.Value = cfg["min_brightness"]?.GetValue<int>() ?? 15;

                    TxtHaUrl.Text = cfg["ha_url"]?.GetValue<string>() ?? "";
                    PwdHaToken.Password = cfg["ha_token"]?.GetValue<string>() ?? "";
                    TxtLuxEntity.Text = cfg["lux_entity"]?.GetValue<string>() ?? "";
                    TxtLightEntity.Text = cfg["light_entity"]?.GetValue<string>() ?? "";
                    TxtOccEntity.Text = cfg["occupancy_entity"]?.GetValue<string>() ?? "";
                    _updatingUi = false;

                    if (string.IsNullOrWhiteSpace(PwdHaToken.Password))
                    {
                        SwitchPage(2);
                    }
                }
            }

            if (root["logs"]?.AsArray() is JsonArray logs)
            {
                TxtLogs.Text = string.Join(Environment.NewLine, logs.Select(x => x?.GetValue<string>() ?? ""));
            }

            if (_currentPage == 0) DrawCurve();
        }
        catch
        {
            TxtStatusLine.Text = "后台服务未响应";
        }
    }

    private void CurveCanvas_SizeChanged(object sender, SizeChangedEventArgs e) => DrawCurve();

    private double GetCurveMaxLog()
    {
        if (_draggingPointIndex >= 0) return _dragMaxLog;
        double maxLux = _curvePoints.Count > 0 ? Math.Max(1000, _curvePoints[^1].Lux) : 1000;
        return Math.Log(maxLux + 1);
    }

    private static double LuxToX(double lux, double w, double maxLog) =>
        CurvePadL + (Math.Log(Math.Max(0, lux) + 1) / maxLog) * (w - CurvePadL - CurvePadR);

    private static double XToLux(double x, double w, double maxLog)
    {
        double t = Math.Clamp((x - CurvePadL) / Math.Max(1, w - CurvePadL - CurvePadR), 0, 1);
        return Math.Max(0, Math.Exp(t * maxLog) - 1);
    }

    private static double BrightToY(double b, double h) =>
        CurvePadT + (1 - Math.Clamp(b, 0, 100) / 100.0) * (h - CurvePadT - CurvePadB);

    private static double YToBright(double y, double h)
    {
        double t = 1 - (y - CurvePadT) / Math.Max(1, h - CurvePadT - CurvePadB);
        return Math.Clamp(t * 100.0, 0, 100);
    }

    private int FindHitPointIndex(Point pos, double w, double h, double maxLog, double hitRadius = 14)
    {
        int best = -1;
        double bestDistSq = hitRadius * hitRadius;
        for (int i = 0; i < _curvePoints.Count; i++)
        {
            double px = LuxToX(_curvePoints[i].Lux, w, maxLog);
            double py = BrightToY(_curvePoints[i].Brightness, h);
            double dx = pos.X - px, dy = pos.Y - py;
            double dSq = dx * dx + dy * dy;
            if (dSq <= bestDistSq)
            {
                bestDistSq = dSq;
                best = i;
            }
        }
        return best;
    }

    private async Task SaveCurveAsync(string? noticeMsg = null)
    {
        _curveHoldUntilUtc = DateTime.UtcNow.AddSeconds(2.5);
        _curvePoints.Sort((a, b) => a.Lux.CompareTo(b.Lux));
        await SaveConfigPatchAsync(c =>
        {
            var arr = new JsonArray();
            foreach (var p in _curvePoints)
            {
                arr.Add(new JsonObject
                {
                    ["lux"] = Math.Round(p.Lux, 1),
                    ["brightness"] = Math.Round(p.Brightness, 1)
                });
            }
            c["curve"] = arr;
        });
        if (!string.IsNullOrEmpty(noticeMsg))
        {
            ShowNotice("曲线已更新", noticeMsg);
        }
    }

    private async void CurveCanvas_MouseLeftButtonDown(object sender, MouseButtonEventArgs e)
    {
        double w = CurveCanvas.ActualWidth, h = CurveCanvas.ActualHeight;
        if (w < 60 || h < 60 || _curvePoints.Count == 0) return;

        var pos = e.GetPosition(CurveCanvas);
        double maxLog = GetCurveMaxLog();
        int idx = FindHitPointIndex(pos, w, h, maxLog);

        if (idx >= 0)
        {
            _dragMaxLog = maxLog;
            _draggingPointIndex = idx;
            _hoveredPointIndex = idx;
            CurveCanvas.CaptureMouse();
            CurveCanvas.Cursor = Cursors.Hand;
            DrawCurve();
            e.Handled = true;
            return;
        }

        // Double-click on empty plot area adds a new control point
        if (e.ClickCount == 2 && pos.X >= CurvePadL && pos.X <= w - CurvePadR && pos.Y >= CurvePadT && pos.Y <= h - CurvePadB)
        {
            double newLux = Math.Round(XToLux(pos.X, w, maxLog));
            double newB = Math.Round(YToBright(pos.Y, h));
            if (_curvePoints.Any(p => Math.Abs(p.Lux - newLux) < 2)) return;

            _curvePoints.Add((newLux, newB));
            _curvePoints.Sort((a, b) => a.Lux.CompareTo(b.Lux));
            DrawCurve();
            await SaveCurveAsync($"新增节点 {newLux:0} lx → {newB:0}%");
            e.Handled = true;
        }
    }

    private void CurveCanvas_MouseMove(object sender, MouseEventArgs e)
    {
        double w = CurveCanvas.ActualWidth, h = CurveCanvas.ActualHeight;
        if (w < 60 || h < 60 || _curvePoints.Count == 0) return;

        var pos = e.GetPosition(CurveCanvas);
        if (_draggingPointIndex >= 0 && _draggingPointIndex < _curvePoints.Count)
        {
            double newB = Math.Round(YToBright(pos.Y, h));
            double newLux = _curvePoints[_draggingPointIndex].Lux;

            // Keep leftmost (0 lx) and rightmost endpoints anchored horizontally; middle points move freely between neighbors
            if (_draggingPointIndex > 0 && _draggingPointIndex < _curvePoints.Count - 1)
            {
                double rawLux = Math.Round(XToLux(pos.X, w, _dragMaxLog));
                double minLux = _curvePoints[_draggingPointIndex - 1].Lux + 1;
                double maxLux = _curvePoints[_draggingPointIndex + 1].Lux - 1;
                if (maxLux >= minLux)
                {
                    newLux = Math.Clamp(rawLux, minLux, maxLux);
                }
            }

            _curvePoints[_draggingPointIndex] = (newLux, newB);
            DrawCurve();
            return;
        }

        int hit = FindHitPointIndex(pos, w, h, GetCurveMaxLog());
        if (hit != _hoveredPointIndex)
        {
            _hoveredPointIndex = hit;
            CurveCanvas.Cursor = hit >= 0 ? Cursors.Hand : Cursors.Arrow;
            DrawCurve();
        }
    }

    private async void CurveCanvas_MouseLeftButtonUp(object sender, MouseButtonEventArgs e)
    {
        if (_draggingPointIndex < 0) return;
        int idx = _draggingPointIndex;
        _curveHoldUntilUtc = DateTime.UtcNow.AddSeconds(2.5);
        _draggingPointIndex = -1;
        CurveCanvas.ReleaseMouseCapture();
        CurveCanvas.Cursor = _hoveredPointIndex >= 0 ? Cursors.Hand : Cursors.Arrow;

        var pt = (idx >= 0 && idx < _curvePoints.Count) ? _curvePoints[idx] : (0, 0);
        DrawCurve();
        await SaveCurveAsync($"已调整节点 {pt.Lux:0} lx → {pt.Brightness:0}%");
    }

    private async void CurveCanvas_MouseRightButtonDown(object sender, MouseButtonEventArgs e)
    {
        double w = CurveCanvas.ActualWidth, h = CurveCanvas.ActualHeight;
        if (w < 60 || h < 60 || _curvePoints.Count <= 2) return;

        var pos = e.GetPosition(CurveCanvas);
        int idx = FindHitPointIndex(pos, w, h, GetCurveMaxLog());
        if (idx > 0 && idx < _curvePoints.Count - 1)
        {
            var removed = _curvePoints[idx];
            _curvePoints.RemoveAt(idx);
            _hoveredPointIndex = -1;
            DrawCurve();
            await SaveCurveAsync($"已删除节点 {removed.Lux:0} lx");
            e.Handled = true;
        }
    }

    private void CurveCanvas_MouseLeave(object sender, MouseEventArgs e)
    {
        if (_draggingPointIndex < 0 && _hoveredPointIndex >= 0)
        {
            _hoveredPointIndex = -1;
            CurveCanvas.Cursor = Cursors.Arrow;
            DrawCurve();
        }
    }

    private void DrawCurve()
    {
        CurveCanvas.Children.Clear();
        double w = CurveCanvas.ActualWidth;
        double h = CurveCanvas.ActualHeight;
        if (w < 60 || h < 60 || _curvePoints.Count == 0) return;

        var pts = _curvePoints;
        double maxLog = GetCurveMaxLog();
        double XOf(double lux) => LuxToX(lux, w, maxLog);
        double YOf(double b) => BrightToY(b, h);

        // Use system accent color dynamically for native Win11 cohesion
        var accentColor = ApplicationAccentColorManager.SystemAccent;
        if (accentColor.A == 0) accentColor = Color.FromRgb(20, 184, 166);
        var accentBrush = new SolidColorBrush(accentColor);

        var gridBrush = new SolidColorBrush(Color.FromArgb(35, 128, 128, 128));
        var labelBrush = new SolidColorBrush(Color.FromArgb(165, 160, 168, 178));

        foreach (int b in new[] { 0, 25, 50, 75, 100 })
        {
            double y = YOf(b);
            CurveCanvas.Children.Add(new Line
            {
                X1 = CurvePadL, Y1 = y, X2 = w - CurvePadR, Y2 = y,
                Stroke = gridBrush, StrokeThickness = 1, StrokeDashArray = [3, 3]
            });
            var tb = new System.Windows.Controls.TextBlock { Text = $"{b}%", FontSize = 12, Foreground = labelBrush };
            Canvas.SetLeft(tb, 6);
            Canvas.SetTop(tb, y - 8);
            CurveCanvas.Children.Add(tb);
        }

        foreach (int lx in new[] { 0, 10, 50, 200, 1000 })
        {
            double x = XOf(lx);
            var tb = new System.Windows.Controls.TextBlock { Text = $"{lx}lx", FontSize = 12, Foreground = labelBrush };
            Canvas.SetLeft(tb, x - 14);
            Canvas.SetTop(tb, h - 22);
            CurveCanvas.Children.Add(tb);
        }

        var areaFig = new PathFigure { StartPoint = new Point(XOf(pts[0].Lux), YOf(0)), IsClosed = true };
        var lineFig = new PathFigure { StartPoint = new Point(XOf(pts[0].Lux), YOf(pts[0].Brightness)), IsClosed = false };
        areaFig.Segments.Add(new LineSegment(new Point(XOf(pts[0].Lux), YOf(pts[0].Brightness)), true));

        for (int i = 1; i < pts.Count; i++)
        {
            var pt = new Point(XOf(pts[i].Lux), YOf(pts[i].Brightness));
            lineFig.Segments.Add(new LineSegment(pt, true));
            areaFig.Segments.Add(new LineSegment(pt, true));
        }
        areaFig.Segments.Add(new LineSegment(new Point(XOf(pts[^1].Lux), YOf(0)), true));

        CurveCanvas.Children.Add(new Path
        {
            Data = new PathGeometry([areaFig]),
            Fill = new LinearGradientBrush(
                Color.FromArgb(80, accentColor.R, accentColor.G, accentColor.B),
                Color.FromArgb(6, accentColor.R, accentColor.G, accentColor.B),
                90),
            IsHitTestVisible = false
        });

        CurveCanvas.Children.Add(new Path
        {
            Data = new PathGeometry([lineFig]),
            Stroke = accentBrush,
            StrokeThickness = 2.5,
            StrokeLineJoin = PenLineJoin.Round,
            IsHitTestVisible = false
        });

        // Live ambient lux indicator (drawn under draggable dots so it never blocks dragging)
        if (_liveLux.HasValue && _liveScreen.HasValue)
        {
            double lx = XOf(_liveLux.Value);
            double ly = YOf(_liveScreen.Value);

            var ring = new Ellipse
            {
                Width = 22, Height = 22,
                Fill = new SolidColorBrush(Color.FromArgb(85, accentColor.R, accentColor.G, accentColor.B)),
                RenderTransformOrigin = new Point(0.5, 0.5),
                RenderTransform = new ScaleTransform(1, 1),
                IsHitTestVisible = false
            };
            Canvas.SetLeft(ring, lx - 11);
            Canvas.SetTop(ring, ly - 11);
            CurveCanvas.Children.Add(ring);

            if (_draggingPointIndex < 0)
            {
                var scaleAnim = new DoubleAnimation(0.7, 1.9, TimeSpan.FromSeconds(1.8)) { RepeatBehavior = RepeatBehavior.Forever };
                var alphaAnim = new DoubleAnimation(0.75, 0.0, TimeSpan.FromSeconds(1.8)) { RepeatBehavior = RepeatBehavior.Forever };
                ((ScaleTransform)ring.RenderTransform).BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
                ((ScaleTransform)ring.RenderTransform).BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim);
                ring.BeginAnimation(OpacityProperty, alphaAnim);
            }

            var liveDot = new Ellipse
            {
                Width = 10, Height = 10,
                Fill = Brushes.White, Stroke = accentBrush, StrokeThickness = 2.5,
                IsHitTestVisible = false
            };
            Canvas.SetLeft(liveDot, lx - 5);
            Canvas.SetTop(liveDot, ly - 5);
            CurveCanvas.Children.Add(liveDot);
        }

        // Draggable curve control points
        for (int i = 0; i < pts.Count; i++)
        {
            var p = pts[i];
            double cx = XOf(p.Lux);
            double cy = YOf(p.Brightness);
            bool active = i == _draggingPointIndex || i == _hoveredPointIndex;
            double d = i == _draggingPointIndex ? 14 : (active ? 12 : 9.5);

            if (active)
            {
                var halo = new Ellipse
                {
                    Width = d + 12, Height = d + 12,
                    Fill = new SolidColorBrush(Color.FromArgb(65, accentColor.R, accentColor.G, accentColor.B)),
                    IsHitTestVisible = false
                };
                Canvas.SetLeft(halo, cx - (d + 12) / 2);
                Canvas.SetTop(halo, cy - (d + 12) / 2);
                CurveCanvas.Children.Add(halo);
            }

            var dot = new Ellipse
            {
                Width = d, Height = d,
                Fill = accentBrush, Stroke = Brushes.White, StrokeThickness = active ? 2.2 : 1.6,
                IsHitTestVisible = false
            };
            Canvas.SetLeft(dot, cx - d / 2);
            Canvas.SetTop(dot, cy - d / 2);
            CurveCanvas.Children.Add(dot);

            if (active)
            {
                var badge = new Border
                {
                    CornerRadius = new CornerRadius(4),
                    Padding = new Thickness(7, 3, 7, 3),
                    Background = new SolidColorBrush(Color.FromRgb(0x2D, 0x2D, 0x2D)),
                    BorderBrush = accentBrush,
                    BorderThickness = new Thickness(1),
                    IsHitTestVisible = false,
                    Child = new System.Windows.Controls.TextBlock
                    {
                        Text = $"{Math.Round(p.Lux)} lx → {Math.Round(p.Brightness)}%",
                        FontSize = 12,
                        FontWeight = FontWeights.SemiBold,
                        Foreground = Brushes.White
                    }
                };
                badge.Measure(new Size(double.PositiveInfinity, double.PositiveInfinity));
                double bw = badge.DesiredSize.Width;
                double bh = badge.DesiredSize.Height;
                double bx = Math.Clamp(cx - bw / 2, CurvePadL, w - CurvePadR - bw);
                double by = cy - bh - 12;
                if (by < 4) by = cy + 14;
                Canvas.SetLeft(badge, bx);
                Canvas.SetTop(badge, by);
                CurveCanvas.Children.Add(badge);
            }
        }
    }

    private async Task SaveConfigPatchAsync(Action<JsonObject> mutate)
    {
        if (_currentConfig == null) return;
        mutate(_currentConfig);
        try
        {
            var content = new StringContent(_currentConfig.ToJsonString(), Encoding.UTF8, "application/json");
            var resp = await _http.PostAsync($"{_baseUrl}/api/config", content);
            if (resp.IsSuccessStatusCode)
            {
                ShowNotice("已保存", "配置已热生效");
                await Task.Delay(250);
                await RefreshStatusAsync();
            }
        }
        catch { ShowNotice("保存失败", "无法连接到后台服务", ControlAppearance.Danger); }
    }

    private async void ToggleSetting_Click(object sender, RoutedEventArgs e)
    {
        if (_updatingUi) return;
        await SaveConfigPatchAsync(c =>
        {
            c["enabled"] = SwEnabled.IsChecked == true;
            c["learning_enabled"] = SwLearning.IsChecked == true;
            c["bidirectional_enabled"] = SwBidir.IsChecked == true;
            c["away_dim_enabled"] = SwAway.IsChecked == true;
        });
    }

    private void SliderThreshold_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (TxtThresholdVal != null) TxtThresholdVal.Text = $"{(int)SliderThreshold.Value}%";
    }

    private async void BtnSaveRules_Click(object sender, RoutedEventArgs e)
    {
        int th = (int)SliderThreshold.Value;
        int away = Math.Clamp((int)(NumAwaySecs.Value ?? 120), 10, 3600);
        int minB = Math.Clamp((int)(NumMinB.Value ?? 15), 0, 60);
        await SaveConfigPatchAsync(c =>
        {
            c["bidirectional_threshold"] = th;
            c["away_delay_secs"] = away;
            c["min_brightness"] = minB;
        });
    }

    private void SliderManual_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (_updatingUi || TxtManualVal == null) return;
        _draggingSlider = true;
        TxtManualVal.Text = $"{(int)SliderManual.Value}%";
    }

    private async void SliderManual_Commit(object sender, MouseButtonEventArgs e)
    {
        _draggingSlider = false;
        int val = (int)SliderManual.Value;
        try
        {
            var body = JsonSerializer.Serialize(new { action = "set_brightness", value = val });
            await _http.PostAsync($"{_baseUrl}/api/action", new StringContent(body, Encoding.UTF8, "application/json"));
        }
        catch { }
    }

    private async void BtnLearnNow_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            await _http.PostAsync($"{_baseUrl}/api/action",
                new StringContent("{\"action\":\"learn_now\"}", Encoding.UTF8, "application/json"));
            ShowNotice("已记录", "当前环境与屏幕亮度已写入曲线");
            _curveHoldUntilUtc = DateTime.MinValue;
            await Task.Delay(300);
            await RefreshStatusAsync();
        }
        catch { }
    }

    private async void BtnResetCurve_Click(object sender, RoutedEventArgs e)
    {
        try
        {
            await _http.PostAsync($"{_baseUrl}/api/action",
                new StringContent("{\"action\":\"reset_curve\"}", Encoding.UTF8, "application/json"));
            ShowNotice("已重置", "已恢复默认对数亮度曲线");
            _curveHoldUntilUtc = DateTime.MinValue;
            await Task.Delay(300);
            await RefreshStatusAsync();
        }
        catch { }
    }

    private record EntityItem(string EntityId, string Label)
    {
        public override string ToString() => Label;
    }

    private static void FillCombo(ComboBox cmb, JsonArray? arr, string currentId)
    {
        cmb.Items.Clear();
        if (arr == null || arr.Count == 0)
        {
            cmb.Visibility = Visibility.Collapsed;
            return;
        }
        EntityItem? selected = null;
        foreach (var node in arr)
        {
            if (node is JsonObject o)
            {
                string eid = o["entity_id"]?.GetValue<string>() ?? "";
                string name = o["name"]?.GetValue<string>() ?? eid;
                string st = o["state"]?.GetValue<string>() ?? "";
                var item = new EntityItem(eid, $"{name} ({st}) — {eid}");
                cmb.Items.Add(item);
                if (eid == currentId) selected = item;
            }
        }
        cmb.Visibility = Visibility.Visible;
        if (selected != null) cmb.SelectedItem = selected;
    }

    private async void BtnProbeHa_Click(object sender, RoutedEventArgs e)
    {
        BtnProbeHa.IsEnabled = false;
        TxtProbeMsg.Text = "正在连接 HA 并扫描实体...";
        try
        {
            var body = JsonSerializer.Serialize(new
            {
                ha_url = TxtHaUrl.Text.Trim(),
                ha_token = PwdHaToken.Password.Trim()
            });
            var resp = await _http.PostAsync($"{_baseUrl}/api/probe-ha",
                new StringContent(body, Encoding.UTF8, "application/json"));
            var text = await resp.Content.ReadAsStringAsync();
            var root = JsonNode.Parse(text)?.AsObject();
            if (root == null || !(root["ok"]?.GetValue<bool>() ?? false))
            {
                string err = root?["error"]?.GetValue<string>() ?? "连接失败";
                TxtProbeMsg.Text = err;
                ShowNotice("连接失败", err, ControlAppearance.Danger);
                return;
            }

            var luxArr = root["lux_entities"]?.AsArray();
            var lightArr = root["light_entities"]?.AsArray();
            var occArr = root["occupancy_entities"]?.AsArray();

            FillCombo(CmbLux, luxArr, TxtLuxEntity.Text.Trim());
            FillCombo(CmbLight, lightArr, TxtLightEntity.Text.Trim());
            FillCombo(CmbOcc, occArr, TxtOccEntity.Text.Trim());

            TxtProbeMsg.Text = $"已发现 {luxArr?.Count ?? 0} 个光感、{lightArr?.Count ?? 0} 盏灯、{occArr?.Count ?? 0} 个存在传感器";
            ShowNotice("发现成功", "请在下方下拉框选择对应设备");
        }
        catch (Exception ex)
        {
            TxtProbeMsg.Text = ex.Message;
            ShowNotice("探测异常", ex.Message, ControlAppearance.Danger);
        }
        finally
        {
            BtnProbeHa.IsEnabled = true;
        }
    }

    private void CmbLux_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (CmbLux.SelectedItem is EntityItem it) TxtLuxEntity.Text = it.EntityId;
    }

    private void CmbLight_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (CmbLight.SelectedItem is EntityItem it) TxtLightEntity.Text = it.EntityId;
    }

    private void CmbOcc_SelectionChanged(object sender, SelectionChangedEventArgs e)
    {
        if (CmbOcc.SelectedItem is EntityItem it) TxtOccEntity.Text = it.EntityId;
    }

    private async void BtnSaveHa_Click(object sender, RoutedEventArgs e)
    {
        await SaveConfigPatchAsync(c =>
        {
            c["ha_url"] = TxtHaUrl.Text.Trim();
            c["ha_token"] = PwdHaToken.Password.Trim();
            c["lux_entity"] = TxtLuxEntity.Text.Trim();
            c["light_entity"] = TxtLightEntity.Text.Trim();
            c["occupancy_entity"] = TxtOccEntity.Text.Trim();
        });
    }
}
