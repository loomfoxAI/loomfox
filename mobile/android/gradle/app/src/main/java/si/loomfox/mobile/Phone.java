package si.loomfox.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.os.Build;
import android.provider.Settings;

/** Small things the app asks Android: this phone's name, its clock and the alerts permission. */
public final class Phone {
    private Phone() {}

    /** The name the computer shows in Settings › Phones: the one set in Android, or the model. */
    public static String name(Activity activity) {
        String name = Settings.Global.getString(activity.getContentResolver(), Settings.Global.DEVICE_NAME);
        if (name == null || name.trim().isEmpty()) name = Build.MODEL;
        if (name == null || name.trim().isEmpty()) name = "Android phone";
        return name.trim();
    }

    /** A moment ({@code seconds} since 1970) as this phone shows the time of day: "9:42" or "21:42". */
    public static String clock(Activity activity, long seconds) {
        return android.text.format.DateFormat.getTimeFormat(activity).format(new java.util.Date(seconds * 1000L));
    }

    /** How far the keyboard covers the window from the bottom, in pixels (0 when it's down). */
    public static int keyboard(Activity activity) {
        android.view.WindowInsets insets = activity.getWindow().getDecorView().getRootWindowInsets();
        if (insets == null) return 0;
        if (Build.VERSION.SDK_INT >= 30) return insets.getInsets(android.view.WindowInsets.Type.ime()).bottom;
        // Before Android 11 the bottom system inset is the keyboard while it's up (and the
        // navigation bar otherwise, which the caller already keeps clear of).
        return insets.getSystemWindowInsetBottom();
    }

    /** Whether Loomfox may post alerts. Before Android 13 apps may, unless turned off in Settings. */
    public static boolean alertsAllowed(Activity activity) {
        if (Build.VERSION.SDK_INT < 33) return true;
        return activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED;
    }

    /** Shows Android's alerts prompt (Android 13 and later); poll {@link #alertsAllowed} for the answer. */
    public static void askAlerts(Activity activity) {
        if (Build.VERSION.SDK_INT < 33) return;
        activity.runOnUiThread(() -> activity.requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 7469));
    }

    /** Whether the phone has any network now: Wi-Fi, mobile data or a VPN such as Tailscale. */
    public static boolean online(Activity activity) {
        android.net.ConnectivityManager net = activity.getSystemService(android.net.ConnectivityManager.class);
        if (net == null) return true;
        android.net.Network active = net.getActiveNetwork();
        if (active == null) return false;
        android.net.NetworkCapabilities caps = net.getNetworkCapabilities(active);
        return caps != null && caps.hasCapability(android.net.NetworkCapabilities.NET_CAPABILITY_INTERNET);
    }

    /** Opens Android's alert settings for Loomfox: the only way back once alerts were refused twice. */
    public static void openAlertSettings(Activity activity) {
        android.content.Intent intent = new android.content.Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(Settings.EXTRA_APP_PACKAGE, activity.getPackageName())
                .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK);
        activity.runOnUiThread(() -> activity.startActivity(intent));
    }
}
