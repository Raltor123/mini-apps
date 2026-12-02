package org.miniapps.distantlens;

import android.Manifest;
import android.app.NativeActivity;
import android.content.pm.PackageManager;
import android.os.Build;
import android.os.Bundle;
import android.view.OrientationEventListener;
import android.view.WindowManager;

/**
 * Activité de Distantlens : la NativeActivity (l'interface et la caméra
 * sont en Rust), plus ce qui demande l'API Java : nom de l'appareil,
 * autorisation d'utiliser la caméra, écran maintenu allumé, façon dont
 * le téléphone est tenu (accéléromètre). Rust appelle
 * les méthodes publiques par JNI, depuis son fil.
 */
public class MainActivity extends NativeActivity {
    private static final int REQ_CAMERA = 1;

    /** Rotation du téléphone en degrés (sens horaire), -1 tant qu'inconnue. */
    private volatile int orientation = -1;
    private OrientationEventListener orientationListener;

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        orientationListener = new OrientationEventListener(this) {
            @Override
            public void onOrientationChanged(int degrees) {
                // Inconnue quand il est posé à plat : on garde la dernière.
                if (degrees != ORIENTATION_UNKNOWN) orientation = degrees;
            }
        };
        if (orientationListener.canDetectOrientation()) orientationListener.enable();
    }

    @Override
    protected void onDestroy() {
        if (orientationListener != null) orientationListener.disable();
        super.onDestroy();
    }

    /** Rotation du téléphone en degrés (0 : tenu droit, 90 : bord gauche en haut…), -1 si inconnue. */
    public int deviceOrientation() {
        return orientation;
    }

    /** Nom de l'appareil, tel que choisi dans les paramètres d'Android (sinon le modèle). */
    public String deviceName() {
        String name = null;
        try {
            name = android.provider.Settings.Global.getString(getContentResolver(), "device_name");
        } catch (Exception ignored) {
        }
        if (name == null || name.trim().isEmpty()) {
            try {
                name = android.provider.Settings.Secure.getString(getContentResolver(), "bluetooth_name");
            } catch (Exception ignored) {
            }
        }
        if (name == null || name.trim().isEmpty()) name = Build.MODEL;
        return name;
    }

    public boolean hasCameraPermission() {
        return checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED;
    }

    /** Boîte d'Android demandant l'accès à la caméra ; Rust relit hasCameraPermission(). */
    public void requestCameraPermission() {
        runOnUiThread(() -> requestPermissions(new String[] {Manifest.permission.CAMERA}, REQ_CAMERA));
    }

    public void keepScreenOn(final boolean on) {
        runOnUiThread(() -> {
            if (on) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
    }
}
