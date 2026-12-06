const EXPERT = {
  zh: { textContext: '允许把选中的文字作为上下文交给助手。', changed: '已修改', effect: '影响', default: '默认值', reset: '恢复默认', enabled: '启用', disabled: '禁用', logLevel: '面板写入日志的最低级别；级别越低日志越大。' },
  zh_TW: { textContext: '允許把選取的文字作為上下文交給助手。', changed: '已變更', effect: '影響', default: '預設值', reset: '恢復預設', enabled: '已啟用', disabled: '已停用', logLevel: '面板寫入日誌的最低級別；級別越低日誌越大。' },
  en: { textContext: 'Lets selected text be handed to the assistant as context.', changed: 'Changed', effect: 'Effect', default: 'Default', reset: 'Reset to default', enabled: 'Enabled', disabled: 'Disabled', logLevel: 'The least severe message the panel writes to its log; lower levels make the log larger.' },
  de: { textContext: 'Ausgewählter Text darf als Kontext an den Assistenten.', changed: 'Geändert', effect: 'Wirkung', default: 'Standard', reset: 'Zurücksetzen', enabled: 'Aktiviert', disabled: 'Deaktiviert', logLevel: 'Die niedrigste Stufe, die das Panel schreibt; niedrigere Stufen machen den Log größer.' },
  fr: { textContext: 'Le texte sélectionné peut servir de contexte à l’assistant.', changed: 'Modifié', effect: 'Effet', default: 'Défaut', reset: 'Réinitialiser', enabled: 'Activé', disabled: 'Désactivé', logLevel: 'Le message le moins grave que le panneau écrit ; un niveau bas agrandit le journal.' },
  es: { textContext: 'El texto seleccionado puede darse al asistente como contexto.', changed: 'Cambiado', effect: 'Efecto', default: 'Predeterminado', reset: 'Restablecer', enabled: 'Habilitado', disabled: 'Deshabilitado', logLevel: 'El mensaje menos grave que escribe el panel; un nivel bajo agranda el registro.' },
  it: { textContext: 'Il testo selezionato può andare all’assistente come contesto.', changed: 'Modificato', effect: 'Effetto', default: 'Predefinito', reset: 'Ripristina', enabled: 'Abilitato', disabled: 'Disattivato', logLevel: 'Il messaggio meno grave che il pannello scrive; un livello basso ingrandisce il registro.' },
  ja: { textContext: '選択した文字を助手の文脈として渡せます。', changed: '変更済み', effect: '影響', default: '既定', reset: '既定に戻す', enabled: '有効', disabled: '無効', logLevel: 'パネルがログに書く最も低いレベル。低いほどログは大きくなります。' },
  ko: { textContext: '선택한 글을 도우미의 맥락으로 넘길 수 있습니다.', changed: '변경됨', effect: '영향', default: '기본값', reset: '기본값으로', enabled: '활성화', disabled: '비활성화', logLevel: '패널이 로그에 쓰는 가장 낮은 수준. 낮을수록 로그가 커집니다.' },
  ru: { textContext: 'Выделенный текст можно передать помощнику как контекст.', changed: 'Изменено', effect: 'Эффект', default: 'По умолчанию', reset: 'Сбросить', enabled: 'Включено', disabled: 'Отключено', logLevel: 'Наименее серьёзное сообщение, которое панель пишет в журнал; ниже уровень — больше журнал.' },
  pt_BR: { textContext: 'O texto selecionado pode ir ao assistente como contexto.', changed: 'Alterado', effect: 'Efeito', default: 'Padrão', reset: 'Redefinir', enabled: 'Ativado', disabled: 'Desativado', logLevel: 'A mensagem menos grave que o painel grava; níveis mais baixos aumentam o registro.' },
  pt: { textContext: 'O texto selecionado pode ir para o assistente como contexto.', changed: 'Alterado', effect: 'Efeito', default: 'Predefinição', reset: 'Repor', enabled: 'Ativado', disabled: 'Desabilitado', logLevel: 'A mensagem menos grave que o painel escreve; níveis mais baixos aumentam o registo.' },
  bg: { textContext: 'Избраният текст може да отиде при асистента като контекст.', changed: 'Променено', effect: 'Ефект', default: 'По подразбиране', reset: 'Нулиране', enabled: 'Включено', disabled: 'Изключено', logLevel: 'Най-лекото съобщение, което панелът пише; по-ниско ниво прави журнала по-голям.' },
  cs: { textContext: 'Vybraný text může jít asistentovi jako kontext.', changed: 'Změněno', effect: 'Účinek', default: 'Výchozí', reset: 'Obnovit', enabled: 'Povoleno', disabled: 'Zakázáno', logLevel: 'Nejméně závažná zpráva, kterou panel zapíše; nižší úroveň zvětší protokol.' },
  pl: { textContext: 'Zaznaczony tekst może trafić do asystenta jako kontekst.', changed: 'Zmieniono', effect: 'Efekt', default: 'Domyślne', reset: 'Przywróć', enabled: 'Włączone', disabled: 'Wyłączony', logLevel: 'Najmniej poważny komunikat, jaki panel zapisuje; niższy poziom powiększa dziennik.' },
  sv: { textContext: 'Markerad text kan ges till assistenten som sammanhang.', changed: 'Ändrad', effect: 'Effekt', default: 'Standard', reset: 'Återställ', enabled: 'Aktiverad', disabled: 'Inaktiverad', logLevel: 'Det minst allvarliga meddelandet panelen skriver; lägre nivå gör loggen större.' },
  tr: { textContext: 'Seçilen yazı yardımcıya bağlam olarak verilebilir.', changed: 'Değişti', effect: 'Etki', default: 'Varsayılan', reset: 'Sıfırla', enabled: 'Etkin', disabled: 'Devre Dışı', logLevel: 'Panelin günlüğe yazdığı en düşük düzey; düzey düştükçe günlük büyür.' },
  uk: { textContext: 'Виділений текст можна передати помічнику як контекст.', changed: 'Змінено', effect: 'Ефект', default: 'Типово', reset: 'Скинути', enabled: 'Увімкнено', disabled: 'Вимкнено', logLevel: 'Найменш серйозне повідомлення, яке панель пише в журнал; нижчий рівень збільшує журнал.' },
}
export function panelExpertTexts(raw) {
  const tag = String(raw || 'en').replace(/-/g, '_')
  if (/^zh/i.test(tag) && /(_TW|_HK|_MO|Hant)/i.test(tag)) return EXPERT.zh_TW
  if (/^zh/i.test(tag)) return EXPERT.zh
  const primary = tag.split('_')[0]
  return EXPERT[tag] || EXPERT[primary] || EXPERT.en
}
