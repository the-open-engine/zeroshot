{{- define "zeroshot.image" -}}
{{- printf "%s:%v" .Values.image.repository (default .Chart.AppVersion .Values.image.tag) -}}
{{- end -}}

{{- define "zeroshot.kubernetesConfig" -}}
{{- $k := .Values.execution.kubernetes -}}
{{- $config := dict
    "coordinatorNamespace" .Release.Namespace
    "instance" .Release.Name
    "namespace" $k.namespace
    "maxConcurrentRuns" .Values.execution.maxConcurrentRuns
    "image" (include "zeroshot.image" .)
    "upstreamProxy" .Values.runner.upstreamProxy
    "checkpoints" .Values.checkpoints -}}
{{- if $k.podTemplateRef -}}
  {{- $_ := set $config "podTemplateRef" $k.podTemplateRef -}}
{{- else -}}
  {{- $resources := dict "cpu" "1" "memory" "2Gi" -}}
  {{- $worker := dict "name" "target" "resources" (dict "requests" $resources "limits" $resources) -}}
  {{- $default := dict "spec" (dict "containers" (list $worker) "nodeSelector" .Values.nodeSelector) -}}
  {{- $_ := set $config "podTemplate" (default $default $k.podTemplate) -}}
{{- end -}}
{{- mustToJson $config -}}
{{- end -}}
