package si.loomfox.mobile;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;

/**
 * Alerts when a bot needs you. An alert says only who ("Mira needs you"): no command, folder or
 * company. Tapping it opens the app on that need, with Needs you underneath.
 *
 * The push service calls {@link #show} when Loomfox Cloud says a bot needs you, so the switch in
 * Settings applies to every alert. Until the app has its Firebase project, only the debug hook
 * in the app calls it.
 */
public final class Alerts {
    private Alerts() {}

    static final String CHANNEL = "needs";
    static final String NEED = "need";
    static final String COMPUTER = "computer";

    /** The need an alert was tapped for, until the app takes it: computer key and need key. */
    private static String[] opened;

    /** Posts "{who} needs you" for need {@code need} on computer {@code computer}. */
    public static void show(Activity activity, String who, String computer, String need) {
        Context context = activity.getApplicationContext();
        if ("off".equals(Keep.read(context, "alerts"))) return;
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        if (manager == null) return;
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, "When a bot needs you", NotificationManager.IMPORTANCE_HIGH));
        Intent tap = new Intent(context, Open.class).putExtra(COMPUTER, computer).putExtra(NEED, need);
        int id = (computer + "/" + need).hashCode();
        PendingIntent open = PendingIntent.getActivity(context, id, tap, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification alert = new Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_alert)
                .setContentTitle(who + " needs you")
                .setContentIntent(open)
                .setAutoCancel(true)
                .setCategory(Notification.CATEGORY_MESSAGE)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .build();
        manager.notify(id, alert);
    }

    static synchronized void opened(String computer, String need) {
        opened = new String[] {computer, need};
    }

    /** The need an alert was tapped for, as "computer\tneed", once; null when there is none. */
    public static synchronized String take(Activity activity) {
        if (opened == null) return null;
        String both = opened[0] + "\t" + opened[1];
        opened = null;
        return both;
    }

    /** Takes the alert's tap and brings the app forward; it shows nothing itself. */
    public static final class Open extends Activity {
        @Override
        protected void onCreate(android.os.Bundle saved) {
            super.onCreate(saved);
            Intent tapped = getIntent();
            String computer = tapped.getStringExtra(COMPUTER);
            String need = tapped.getStringExtra(NEED);
            if (computer != null && need != null) opened(computer, need);
            Intent app = getPackageManager().getLaunchIntentForPackage(getPackageName());
            if (app != null) startActivity(app.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            finish();
        }
    }
}
