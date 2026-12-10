using System.Net.Http;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Shapes;
using System.Windows.Threading;

namespace AutoBrightnessUI;

public partial class MainWindow : Window
{
    private readonly string _baseUrl;
    private readonly HttpClient _http = new() { Timeout = TimeSpan.FromSeconds(8) };
    private readonly DispatcherTimer _timer;
    private JsonObject? _currentConfig;
    private List<(double Lux, double Brightness)> _curvePoints = [];
    private double? _liveLux;
    private int? _liveScreen;
    private bool _formInitialized;
    private bool _updatingUi;
    private bool _draggingSlider;

    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);

    public MainWindow(int port)
    {
        InitializeComponent();
        _baseUrl = $"http://127.0.0.1:{port}";
        _timer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(2200) };
        _timer.Tick += async (_, _) => await RefreshStatusAsync();
    }

    private async void Window_Loaded(object sender, RoutedEventArgs e)
    {
        ApplyWin11Mica();
        PlayEntranceAnimation();
        await RefreshStatusAsync();
        _timer.Start();
    }

    private void ApplyWin11Mica()
    {
        try
        {
            var hwnd = new WindowInteropHelper(this).Handle;
            if (hwnd == IntPtr.Zero) return;
            // DWMWA_SYSTEMBACKDROP_TYPE (38) = DWMSBT_MAINWINDOW (2 = Mica)
            int mica = 2;
            DwmSetWindowAttribute(hwnd, 38, ref mica, sizeof(int));
            // DWMWA_WINDOW_CORNER_PREFERENCE (33) = DWMWCP_ROUND (2)
            int round = 2;
            DwmSetWindowAttribute(hwnd, 33, ref round, sizeof(int));
        }
        catch { }
    }

    private void PlayEntranceAnimation()
    {
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        var fade = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(280)) { EasingFunction = ease };
        var slide = new DoubleAnimation(12, 0, TimeSpan.FromMilliseconds(320)) { EasingFunction = ease };
        RootGrid.BeginAnimation(OpacityProperty, fade);
        RootSlide.BeginAnimation(TranslateTransform.YProperty, slide);
    }

    private void ShowToast(string message)
    {
        TxtToast.Text = message;
        var ease = new CubicEase { EasingMode = EasingMode.EaseOut };
        var sb = new Storyboard();

        var fadeIn = new DoubleAnimation(0, 1, TimeSpan.FromMilliseconds(180)) { EasingFunction = ease };
        var slideIn = new DoubleAnimation(14, 0, TimeSpan.FromMilliseconds(200)) { EasingFunction = ease };
        var fadeOut = new DoubleAnimation(1, 0, TimeSpan.FromMilliseconds(260))
        {
            BeginTime = TimeSpan.FromMilliseconds(2200),
            EasingFunction = ease
        };

        Storyboard.SetTarget(fadeIn, ToastBorder);
        Storyboard.SetTargetProperty(fadeIn, new PropertyPath(OpacityProperty));
        Storyboard.SetTarget(slideIn, ToastSlide);
        Storyboard.SetTargetProperty(slideIn, new PropertyPath(TranslateTransform.YProperty));
        Storyboard.SetTarget(fadeOut, ToastBorder);
        Storyboard.SetTargetProperty(fadeOut, new PropertyPath(OpacityProperty));

        sb.Children.Add(fadeIn);
        sb.Children.Add(slideIn);
        sb.Children.Add(fadeOut);
        sb.Begin();
    }

    private async Task RefreshStatusAsync()
    {
        try
        {
            var json = await _http.GetStringAsync($"{_baseUrl}/api/status");
            var root = JsonNode.Parse(json)?.AsObject();
            if (root == null) return;

            bool haOk = root["ha_connected"]?.GetValue<bool>() ?? false;
            DotHa.Fill = new SolidColorBrush(haOk ? Color.FromRgb(16, 185, 129) : Color.FromRgb(217, 119, 6));
            TxtHaStatus.Text = haOk ? "HA 已连接" : "HA 未连接";

            var disp = root["display"]?.AsObject();
            bool ddcOk = disp?["supported"]?.GetValue<bool>() ?? false;
            DotDdc.Fill = new SolidColorBrush(ddcOk ? Color.FromRgb(16, 185, 129) : Color.FromRgb(217, 119, 6));
            TxtDdcStatus.Text = ddcOk ? (disp?["name"]?.GetValue<string>() ?? "DDC/CI 就绪") : "未检测到 DDC/CI";

            _liveLux = root["lux"]?.GetValue<double>();
            _liveScreen = root["screen_brightness"]?.GetValue<int>();

            TxtLux.Text = _liveLux.HasValue ? $"{Math.Round(_liveLux.Value)} lx" : "--";
            TxtScreen.Text = _liveScreen.HasValue ? $"{_liveScreen.Value}%" : "--";

            bool awayDim = root["is_away_dimmed"]?.GetValue<bool>() ?? false;
            bool paused = root["paused_by_manual"]?.GetValue<bool>() ?? false;
            TxtScreenSub.Text = awayDim ? "离座省电模式" : paused ? "手动优先暂停中" : (disp?["backend"]?.GetValue<string>() ?? "DDC/CI");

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

                if (!_formInitialized)
                {
                    _formInitialized = true;
                    _updatingUi = true;
                    ChkEnabled.IsChecked = cfg["enabled"]?.GetValue<bool>() ?? true;
                    ChkLearning.IsChecked = cfg["learning_enabled"]?.GetValue<bool>() ?? true;
                    ChkBidir.IsChecked = cfg["bidirectional_enabled"]?.GetValue<bool>() ?? true;
                    ChkAway.IsChecked = cfg["away_dim_enabled"]?.GetValue<bool>() ?? true;

                    int th = cfg["bidirectional_threshold"]?.GetValue<int>() ?? 15;
                    SliderThreshold.Value = th;
                    TxtThresholdVal.Text = $"{th}%";

                    TxtAwaySecs.Text = (cfg["away_delay_secs"]?.GetValue<int>() ?? 120).ToString();
                    TxtMinB.Text = (cfg["min_brightness"]?.GetValue<int>() ?? 15).ToString();

                    TxtHaUrl.Text = cfg["ha_url"]?.GetValue<string>() ?? "";
                    PwdHaToken.Password = cfg["ha_token"]?.GetValue<string>() ?? "";
                    TxtLuxEntity.Text = cfg["lux_entity"]?.GetValue<string>() ?? "";
                    TxtLightEntity.Text = cfg["light_entity"]?.GetValue<string>() ?? "";
                    TxtOccEntity.Text = cfg["occupancy_entity"]?.GetValue<string>() ?? "";
                    _updatingUi = false;

                    if (string.IsNullOrWhiteSpace(PwdHaToken.Password))
                    {
                        MainTabs.SelectedIndex = 1;
                    }
                }
            }

            if (root["logs"]?.AsArray() is JsonArray logs)
            {
                TxtLogs.Text = string.Join(Environment.NewLine, logs.Select(x => x?.GetValue<string>() ?? ""));
            }

            DrawCurve();
        }
        catch
        {
            DotHa.Fill = new SolidColorBrush(Color.FromRgb(239, 68, 68));
            TxtHaStatus.Text = "后台服务未响应";
        }
    }

    private void CurveCanvas_SizeChanged(object sender, SizeChangedEventArgs e) => DrawCurve();

    private void DrawCurve()
    {
        CurveCanvas.Children.Clear();
        double w = CurveCanvas.ActualWidth;
        double h = CurveCanvas.ActualHeight;
        if (w < 60 || h < 60 || _curvePoints.Count == 0) return;

        var pts = _curvePoints.OrderBy(p => p.Lux).ToList();
        double padL = 42, padR = 20, padT = 16, padB = 26;
        double maxLog = Math.Log(Math.Max(1000, pts[^1].Lux) + 1);
        double XOf(double lux) => padL + (Math.Log(Math.Max(0, lux) + 1) / maxLog) * (w - padL - padR);
        double YOf(double b) => padT + (1 - Math.Clamp(b, 0, 100) / 100.0) * (h - padT - padB);

        var gridBrush = new SolidColorBrush(Color.FromArgb(35, 128, 128, 128));
        var labelBrush = new SolidColorBrush(Color.FromArgb(145, 130, 140, 150));

        foreach (int b in new[] { 0, 25, 50, 75, 100 })
        {
            double y = YOf(b);
            CurveCanvas.Children.Add(new Line
            {
                X1 = padL, Y1 = y, X2 = w - padR, Y2 = y,
                Stroke = gridBrush, StrokeThickness = 1, StrokeDashArray = [3, 3]
            });
            var tb = new TextBlock { Text = $"{b}%", FontSize = 10.5, Foreground = labelBrush };
            Canvas.SetLeft(tb, 6);
            Canvas.SetTop(tb, y - 7);
            CurveCanvas.Children.Add(tb);
        }

        foreach (int lx in new[] { 0, 10, 50, 200, 1000 })
        {
            double x = XOf(lx);
            var tb = new TextBlock { Text = $"{lx}lx", FontSize = 10.5, Foreground = labelBrush };
            Canvas.SetLeft(tb, x - 12);
            Canvas.SetTop(tb, h - 20);
            CurveCanvas.Children.Add(tb);
        }

        // Filled area + smooth polyline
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

        var areaPath = new Path
        {
            Data = new PathGeometry([areaFig]),
            Fill = new LinearGradientBrush(Color.FromArgb(85, 20, 184, 166), Color.FromArgb(6, 20, 184, 166), 90)
        };
        CurveCanvas.Children.Add(areaPath);

        var linePath = new Path
        {
            Data = new PathGeometry([lineFig]),
            Stroke = new SolidColorBrush(Color.FromRgb(20, 184, 166)),
            StrokeThickness = 2.6,
            StrokeLineJoin = PenLineJoin.Round
        };
        CurveCanvas.Children.Add(linePath);

        // Anchor dots
        foreach (var p in pts)
        {
            var dot = new Ellipse
            {
                Width = 9, Height = 9,
                Fill = new SolidColorBrush(Color.FromRgb(20, 184, 166)),
                Stroke = Brushes.White, StrokeThickness = 1.6,
                ToolTip = $"{Math.Round(p.Lux)} lx → {Math.Round(p.Brightness)}%"
            };
            Canvas.SetLeft(dot, XOf(p.Lux) - 4.5);
            Canvas.SetTop(dot, YOf(p.Brightness) - 4.5);
            CurveCanvas.Children.Add(dot);
        }

        // Animated live pulse dot
        if (_liveLux.HasValue && _liveScreen.HasValue)
        {
            double lx = XOf(_liveLux.Value);
            double ly = YOf(_liveScreen.Value);

            var ring = new Ellipse
            {
                Width = 22, Height = 22,
                Fill = new SolidColorBrush(Color.FromArgb(95, 20, 184, 166)),
                RenderTransformOrigin = new Point(0.5, 0.5),
                RenderTransform = new ScaleTransform(1, 1)
            };
            Canvas.SetLeft(ring, lx - 11);
            Canvas.SetTop(ring, ly - 11);
            CurveCanvas.Children.Add(ring);

            var scaleAnim = new DoubleAnimation(0.7, 1.9, TimeSpan.FromSeconds(1.8)) { RepeatBehavior = RepeatBehavior.Forever };
            var alphaAnim = new DoubleAnimation(0.75, 0.0, TimeSpan.FromSeconds(1.8)) { RepeatBehavior = RepeatBehavior.Forever };
            ((ScaleTransform)ring.RenderTransform).BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
            ((ScaleTransform)ring.RenderTransform).BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim);
            ring.BeginAnimation(OpacityProperty, alphaAnim);

            var liveDot = new Ellipse
            {
                Width = 12, Height = 12,
                Fill = new SolidColorBrush(Color.FromRgb(13, 148, 136)),
                Stroke = Brushes.White, StrokeThickness = 2,
                ToolTip = $"当前实时: {Math.Round(_liveLux.Value)} lx · 屏幕 {_liveScreen.Value}%"
            };
            Canvas.SetLeft(liveDot, lx - 6);
            Canvas.SetTop(liveDot, ly - 6);
            CurveCanvas.Children.Add(liveDot);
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
                ShowToast("设置已保存并生效");
                await Task.Delay(250);
                await RefreshStatusAsync();
            }
        }
        catch { ShowToast("保存失败"); }
    }

    private async void ToggleSetting_Click(object sender, RoutedEventArgs e)
    {
        if (_updatingUi) return;
        await SaveConfigPatchAsync(c =>
        {
            c["enabled"] = ChkEnabled.IsChecked == true;
            c["learning_enabled"] = ChkLearning.IsChecked == true;
            c["bidirectional_enabled"] = ChkBidir.IsChecked == true;
            c["away_dim_enabled"] = ChkAway.IsChecked == true;
        });
    }

    private void SliderThreshold_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (TxtThresholdVal != null) TxtThresholdVal.Text = $"{(int)SliderThreshold.Value}%";
    }

    private async void BtnSaveRules_Click(object sender, RoutedEventArgs e)
    {
        int th = (int)SliderThreshold.Value;
        int away = int.TryParse(TxtAwaySecs.Text, out int a) ? Math.Clamp(a, 10, 3600) : 120;
        int minB = int.TryParse(TxtMinB.Text, out int m) ? Math.Clamp(m, 0, 60) : 15;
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
            ShowToast("已记住当前环境与屏幕亮度");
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
            ShowToast("已重置为默认对数曲线");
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
                ShowToast(err);
                return;
            }

            var luxArr = root["lux_entities"]?.AsArray();
            var lightArr = root["light_entities"]?.AsArray();
            var occArr = root["occupancy_entities"]?.AsArray();

            FillCombo(CmbLux, luxArr, TxtLuxEntity.Text.Trim());
            FillCombo(CmbLight, lightArr, TxtLightEntity.Text.Trim());
            FillCombo(CmbOcc, occArr, TxtOccEntity.Text.Trim());

            TxtProbeMsg.Text = $"已发现 {luxArr?.Count ?? 0} 个光感、{lightArr?.Count ?? 0} 盏灯、{occArr?.Count ?? 0} 个存在传感器";
            ShowToast("连接成功！请在下方下拉框选择设备");
        }
        catch (Exception ex)
        {
            TxtProbeMsg.Text = ex.Message;
            ShowToast("探测异常");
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
