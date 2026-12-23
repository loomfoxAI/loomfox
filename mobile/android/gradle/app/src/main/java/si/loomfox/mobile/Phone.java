package si.loomfox.mobile;

import android.Manifest;
import android.app.Activity;
import android.content.pm.PackageManager;
import android.os.Build;
import android.provider.Settings;

/** Small things the app asks Android: this phone's name and the alerts permission. */
public final class Phone {
    private Phone() {}

    /** The name the computer shows in Settings › Phones: the one set in Android, or the model. */
    public static String name(Activity activity) {
        String name = Settings.Global.getString(activity.getContentResolver(), Settings.Global.DEVICE_NAME);
        if (name == null || name.trim().isEmpty()) name = Build.MODEL;
        if (name == null || name.trim().isEmpty()) name = "Android phone";
        return name.trim();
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
}
