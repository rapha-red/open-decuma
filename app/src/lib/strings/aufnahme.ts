// Texts of guided capture (#239, ADR 0053): hints while aiming, the camera without permission, a
// picture below the quality limits. German and English.
export const AUFNAHME = {
  'k3.h.naeher': { de: 'Näher ran: der Beleg soll das Bild füllen.', en: 'Move closer: the Beleg should fill the picture.' },
  'k3.h.rand': { de: 'Etwas zurück: alle vier Kanten ins Bild.', en: 'Move back a little: all four edges in the picture.' },
  'k3.h.dunkel': { de: 'Zu dunkel: mehr Licht oder ans Fenster.', en: 'Too dark: more light, or move to a window.' },
  'k3.h.blend': { de: 'Blendlicht: den Beleg etwas kippen.', en: 'Glare: tilt the Beleg a little.' },
  'k3.h.ruhig': { de: 'Ruhig halten, bis das Bild scharf ist.', en: 'Hold still until the picture is sharp.' },
  'k3.h.gut': { de: 'Gut so. Jetzt auslösen.', en: 'Good. Take the photo now.' },
  'k3.sucher': { de: 'Kamerabild', en: 'Camera view' },
  'k3.ohne_kamera': { de: 'Ohne Zugriff auf die Kamera: nimm das Foto mit der Kamera-App auf oder lade eine Datei hoch.', en: 'Without access to the camera: take the photo with the camera app or upload a file.' },
  'karte.neu_aufnehmen': { de: 'Bitte neu aufnehmen', en: 'Please capture again' },
  'k3.seite': { de: 'Seite {n}: {grund}', en: 'Page {n}: {grund}' },
  'k3.ungelesen': { de: 'Trotzdem ablegen', en: 'Store it anyway' },
  'k3.ungelesen.tip': { de: 'Der Beleg wird ungelesen abgelegt; du trägst seine Daten von Hand ein.', en: 'The Beleg is stored unread; you enter its data by hand.' },
  'k3.verwerfen': { de: 'Verwerfen', en: 'Discard' },
} satisfies Record<string, { de: string; en: string }>
